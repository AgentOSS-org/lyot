use super::{INPUT_LIMIT, Profile, benchmark, render, text, validate};
use serde_json::{Value, json};

const INBOX: &str = include_str!("../../examples/inbox.json");
const CHECKS: &str = include_str!("../../examples/checks.json");

fn profile(input: &str) -> Profile {
    serde_json::from_str(input).expect("test profile")
}

#[test]
fn measure_actual_inbox_with_both_encodings() {
    for (model, baseline) in [("o200k_base", 38), ("cl100k_base", 37)] {
        let p = Profile {
            tokenizer: model.into(),
            ..Profile::default()
        };
        let chat = render(INBOX, &p).expect("known inbox");
        assert_eq!(chat.format, "chat");
        assert_eq!(
            chat.text,
            "@build: The build passed on Linux.\n@build: Check the docs before merging.\n[1 more message]"
        );
        assert_eq!((chat.input_tokens, chat.output_tokens), (137, 23));
        assert!(
            chat.omitted
                .contains(&"/conversations/*/messages/*/id".into())
        );
        assert!(chat.fields.contains(&"/left/messages".into()));
        assert!(!chat.omitted.contains(&"/left/messages".into()));
        assert_eq!(
            render(CHECKS, &p).expect("CI checks").output_tokens,
            baseline
        );
    }
}

#[test]
fn unfamiliar_inbox_preserves_every_field_unless_strict() {
    let strict = profile(r#"{"format":"chat"}"#);
    for input in [
        INBOX.replacen('{', r#"{"error":"keep this","#, 1),
        INBOX.replacen("\"body\"", "\"attachment\"", 1),
        INBOX.replacen("\"age_s\": 1", "\"age_s\": false", 1),
        String::from(r#"{"conversations":[],"left":[1,2]}"#),
        String::from(
            r#"{"conversations":[{"in":"@a","messages":[["@a","private",1,2,3]]}],"left":{"messages":0}}"#,
        ),
    ] {
        let fallback = render(&input, &Profile::default()).expect("compact fallback");
        assert_eq!(fallback.format, "compact");
        assert!(fallback.omitted.is_empty());
        assert!(!fallback.notes.is_empty());
        assert_eq!(
            serde_json::from_str::<Value>(&fallback.text).unwrap(),
            serde_json::from_str::<Value>(&input).unwrap()
        );
        assert!(render(&input, &strict).is_err());
    }
}

#[test]
fn chat_extras_and_multiple_threads() {
    let p = profile(r#"{"format":"chat","keep":["from","body","id","age_s","tokens"]}"#);
    let view = render(INBOX, &p).expect("selected metadata");
    assert_eq!(view.omitted, vec!["/left/tokens"]);
    assert!(view.text.starts_with("#1 age_s=0 tokens=6 @build: "));
    assert!(render(&INBOX.replace("\"id\": 1", "\"id\": null"), &p).is_err());
    let input = r##"{"conversations":[{"in":"#a","messages":[{"body":"alpha\n@other: spoof\u001b\u202e","from":"@sam"}]},{"in":"#b","messages":[]}],"left":{"messages":2}}"##;
    let chat = render(input, &Profile::default()).unwrap();
    assert_eq!(
        chat.text,
        "[#a]\n@sam: alpha\\n@other: spoof\\u001b\\u202e\n[#b]\n[no messages]\n[2 more messages]"
    );
}

#[test]
fn validation_rejects_ambiguous_or_unknown_rules() {
    for invalid in [
        r#"[]"#,
        r#"{"unknown":true}"#,
        r#"{"keep":[],"keep":["a"]}"#,
        r#"{"rename":{"a":"x","a":"y"}}"#,
    ] {
        assert!(serde_json::from_str::<Profile>(invalid).is_err());
    }
    for invalid in [
        r#"{"format":"invalid"}"#,
        r#"{"tokenizer":"other"}"#,
        r#"{"max_tokens":0}"#,
        r#"{"rows":"/x~2"}"#,
        r#"{"rows":"bad"}"#,
        r#"{"keep":["id","id"]}"#,
        r#"{"keep":["a"],"remove":["a"]}"#,
        r#"{"keep":["a","b"],"rename":{"a":"b"}}"#,
        r#"{"transform":{"id":"eval"}}"#,
        r#"{"remove":["id"],"transform":{"id":"lower"}}"#,
        r#"{"format":"chat","keep":["body"]}"#,
        r#"{"rows":"/a~1b/0","retain":["a/b"]}"#,
        r#"{"remove":["secret"],"retain":["secret"]}"#,
    ] {
        assert!(validate(&profile(invalid)).is_err(), "{invalid}");
    }
}

#[test]
fn all_requested_fields_are_mandatory_and_errors_are_safe() {
    let p = profile(r#"{"keep":["a","b"]}"#);
    let input = r#"[{"a":"do-not-log","b":123},{"a":null}]"#;
    let err = render(input, &p).expect_err("missing b");
    assert!(err.contains("row 2, column 2"));
    assert!(!err.contains("do-not-log"));
    assert!(benchmark(input, &p).is_err());
    assert!(render(input, &profile(r#"{"remove":["b"]}"#)).is_err());
    assert!(render(input, &profile(r#"{"transform":{"a":"length"}}"#)).is_err());
    assert!(render(input, &profile(r#"{"rename":{"b":"a"}}"#)).is_err());
    assert!(render(input, &profile(r#"{"format":"table"}"#)).is_err());
    assert_eq!(render(input, &Profile::default()).unwrap().text, input);
}

#[test]
fn preserve_large_numbers_lexemes_and_unusual_keys() {
    for input in [
        r#"[-0,1e400,1e-400,9999999999999999999999999,1.234567890123456789]"#,
        r#"{"$serde_json::private::RawValue":"null"}"#,
        r#"{"$serde_json::private::Number":"123"}"#,
        r#"{"🚀":["café",true,null,false]}"#,
    ] {
        assert_eq!(render(input, &Profile::default()).unwrap().text, input);
    }
    let unsafe_key = render(r#"{"x\u001b\u202e":true}"#, &Profile::default()).unwrap();
    assert_eq!(unsafe_key.fields, vec!["/x\\u001b\\u202e"]);
}

#[test]
fn enforce_bounds_and_reject_duplicates_and_truncation() {
    let nested = |count| format!("{}{}", "[".repeat(count), "]".repeat(count));
    assert!(render(&nested(64), &Profile::default()).is_ok());
    for input in [
        "{} {}".into(),
        nested(65),
        format!("[{}1]", "1,".repeat(1_999_999)),
        " ".repeat(INPUT_LIMIT + 1),
        r#"{"x":1,"\u0078":2}"#.into(),
        r#"{"x":[0,1"#.into(),
        r#""\uD800""#.into(),
        "1".repeat(4301),
    ] {
        assert!(render(&input, &Profile::default()).is_err());
    }
}

#[test]
fn pointer_selection_and_retained_siblings() {
    let input = r#"{"a/b":[{"~":[{"x":1,"n":true},{"x":null,"n":false}]}],"next":"k","secret":10}"#;
    let mut p = profile(r#"{"rows":"/a~1b/0/~0","format":"table","keep":["x"],"retain":["next"]}"#);
    let out = render(input, &p).unwrap();
    assert_eq!(
        out.text,
        r#"{"retained":{"next":"k"},"columns":["x"],"rows":[[1],[null]]}"#
    );
    assert_eq!(out.omitted, vec!["/a~1b/0/~0/*/n", "/secret"]);
    p.rows = "/a~1b/00/~0".into();
    assert!(render(input, &p).is_err());
    p.rows = "/a~1b/0/~0".into();
    p.retain = vec!["missing".into()];
    assert!(render(input, &p).is_err());
}

#[test]
fn transforms_run_before_rename_and_preserve_requested_order() {
    let input = r#"[{"a":"Straße","b":"É","c":"🍀","d":[1,2],"e":{"x":0},"drop":"hidden"}]"#;
    let p = profile(
        r#"{"format":"lines","keep":["d","b","a","c","e"],"transform":{"a":"upper","b":"lower","c":"length","d":"length","e":"length"},"rename":{"a":"title"}}"#,
    );
    let out = render(input, &p).unwrap();
    assert_eq!(out.text, r#"{"d":2,"b":"é","title":"STRASSE","c":1,"e":1}"#);
    for view in benchmark(input, &p).unwrap() {
        assert!(!view.text.contains("hidden"));
    }
}

#[test]
fn choose_measured_table_preserving_sibling_data() {
    let items = vec![json!({"long_column_name":1,"full_name":"A","count":3}); 64];
    for data in [
        json!(&items),
        json!({"items":items,"status":"warning","more":true}),
    ] {
        let options = benchmark(&data.to_string(), &Profile::default()).unwrap();
        let chosen = &options[0];
        assert_eq!(chosen.format, "table");
        assert!(chosen.omitted.is_empty());
        assert!(
            chosen.output_tokens
                < options
                    .iter()
                    .find(|v| v.format == "compact")
                    .unwrap()
                    .output_tokens
        );
        let table: Value = serde_json::from_str(&chosen.text).unwrap();
        assert_eq!(table["rows"].as_array().unwrap().len(), 64);
        if data.is_object() {
            assert_eq!(table["list"], "items");
            assert_eq!(table["retained"], json!({"more":true,"status":"warning"}));
        }
    }
}

#[test]
fn token_budget_never_truncates() {
    assert_eq!(
        render(INBOX, &profile(r#"{"max_tokens":23}"#))
            .unwrap()
            .output_tokens,
        23
    );
    let err = render(INBOX, &profile(r#"{"max_tokens":22}"#)).expect_err("over budget");
    assert!(err.contains("23 tokens"));
    assert!(!err.contains("@build"));
    assert!(
        benchmark(INBOX, &profile(r#"{"max_tokens":23}"#))
            .unwrap()
            .iter()
            .all(|view| view.output_tokens <= 23)
    );
}

#[test]
fn large_whitespace_run_is_handled_without_panic() {
    let data = format!("\"{}\"", " ".repeat(2_000_000));
    match render(&data, &Profile::default()) {
        Ok(result) => assert_eq!(result.text, data),
        Err(message) => assert!(message.contains("Tokenizer limit")),
    }
}

#[test]
fn extract_handles_missing_and_null_separately() {
    assert_eq!(
        super::extract(CHECKS, "/checks/0/result").unwrap(),
        r#""passed""#
    );
    assert_eq!(
        super::extract(r#"{"a/b":{"~":null}}"#, "/a~1b/~0").unwrap(),
        "null"
    );
    assert_eq!(
        super::extract(" [12345678901234567890123456] ", "/0").unwrap(),
        "12345678901234567890123456"
    );
    for path in ["bad", "/checks/*/result", "/checks/01", "/~x"] {
        let message = super::extract(CHECKS, path).unwrap_err();
        assert!(!message.contains("unit"));
    }
}

#[test]
fn diagnostic_output_omits_values_and_field_names() {
    let view = render(
        r#"{"sensitive-key":"sensitive-value"}"#,
        &Profile::default(),
    )
    .unwrap();
    assert!(!format!("{view:?}").contains("sensitive"));
}

#[test]
fn generated_records_round_trip_without_projection() {
    for n in [0, 1, 2, 3, 8, 64, 256] {
        let rows = (0..n)
            .map(|index| {
                json!({
                    "number":index,"long_field_name":format!("row {index}"),"a/b":true,
                    "cells":[null,index,"אℓ𝕡ha","🙌"], "~":{"value":"x\t\n\u{0085}"},
                })
            })
            .collect::<Vec<_>>();
        for doc in [
            json!(&rows),
            json!({"results":rows,"cursor":"next","ok":true}),
        ] {
            let result = render(&doc.to_string(), &Profile::default()).unwrap();
            let data: Value = serde_json::from_str(&result.text).unwrap();
            if result.format == "compact" {
                assert_eq!(data, doc);
            } else {
                assert_eq!(result.format, "table");
                let keys = data["columns"].as_array().unwrap();
                let restored = data["rows"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|values| {
                        let row = values.as_array().unwrap();
                        assert_eq!(row.len(), keys.len());
                        Value::Object(
                            keys.iter()
                                .zip(row)
                                .map(|(key, v)| (key.as_str().unwrap().to_owned(), v.clone()))
                                .collect(),
                        )
                    })
                    .collect::<Vec<_>>();
                assert_eq!(rows, restored);
                if doc.is_object() {
                    assert_eq!(data["retained"], json!({"cursor":"next","ok":true}));
                    assert_eq!(data["list"], "results");
                }
            }
            assert!(result.omitted.is_empty());
        }
    }
}

#[test]
fn observed_contract_relative_presence_and_types() {
    use super::contract::Shape;
    let shape = |s: &str| Shape::inspect(s).expect("valid shape");
    let original = shape(r#"[{"k":true,"meta":{"n":1}},{"k":null},{"k":false,"meta":{"n":2}}]"#);
    for sample in [r#"[]"#, r#"[{"k":null}]"#, r#"[{"k":true,"meta":{"n":7}}]"#] {
        assert_eq!(original.diff(&shape(sample)).count, 0);
    }
    for sample in [
        r#"[{"k":false,"meta":{}}]"#,
        r#"[{"k":true},{}]"#,
        r#"[{"k":"false"}]"#,
        r#"[{"k":false,"meta":{"n":1e3}}]"#,
    ] {
        assert_eq!(original.diff(&shape(sample)).count, 1);
    }
    let same = shape(r#"[{"k":true},{"meta":{"n":99},"k":null}]"#);
    assert_eq!(original.fingerprint(), same.fingerprint());
}

#[test]
fn contract_distinguishes_literal_wildcard_and_array_items() {
    use super::contract::Shape;
    let data =
        Shape::inspect(r#"{"*":1,"~2":true,"a/b":[{"":null}],"a":{"b":true}}"#).expect("input");
    let text = data.canonical().expect("serialized");
    for path in ["/~2", "/~02", "/a~1b/*/", "/a/b"] {
        assert!(text.contains(&format!("\"{path}\"")));
    }
    assert!(!text.contains("/*/b"));
    assert!(Shape::inspect(r#"{"a":1,"\u0061":2}"#).is_err());
    assert!(Shape::inspect(r#"{"\u202e":0}"#).is_err());
    let wide = (0..2049)
        .map(|n| (n.to_string(), n))
        .collect::<std::collections::BTreeMap<_, _>>();
    assert!(Shape::inspect(&json!(wide).to_string()).is_err());
}

#[test]
fn contract_bounded_diagnostics_do_not_accept_wide_inputs() {
    use super::contract::Shape;
    let a = Shape::inspect("{}").expect("input");
    let fields = (0..100)
        .map(|n| (format!("sensitive{n}"), "untrusted"))
        .collect::<std::collections::BTreeMap<_, _>>();
    let b = Shape::inspect(&json!(fields).to_string()).expect("input");
    let delta = a.diff(&b);
    assert_eq!(delta.count, 100);
    assert_eq!(delta.changes.len(), 24);
    assert!(delta.truncated);
    assert!(!format!("{delta:?} {b:?}").contains("sensitive"));
    assert!(!json!(delta).to_string().contains("untrusted"));
}

#[test]
fn an_exact_name_wins_over_a_path_or_a_mark() {
    let input = r#"[{"a.b":1,"a":{"b":2,"c.d/e":3},"q?":4,"q":5},{"a.b":6,"a":{"b":7,"c.d/e":8},"q?":9,"q":0}]"#;
    let p = profile(r#"{"keep":["a.b","a.c.d/e","q?"],"format":"table"}"#);
    let view = render(input, &p).unwrap();
    assert_eq!(
        view.text,
        r#"{"columns":["a.b","a.c.d/e","q?"],"rows":[[1,3,4],[6,8,9]]}"#
    );
    // The inventory agrees with the output about what was left out.
    assert_eq!(view.omitted, ["/*/a/b", "/*/q"]);
    // A name that some record has exactly is never read as a path elsewhere.
    let mixed = r#"[{"a.b":1},{"a":{"b":2}}]"#;
    let error = render(mixed, &profile(r#"{"keep":["a.b"]}"#)).unwrap_err();
    assert!(error.contains("row 2, column 1"), "{error}");
}

#[test]
fn a_missing_field_stops_unless_it_is_marked() {
    let input = r#"[{"id":1,"note":"x","by":{"name":"a"}},{"id":2,"by":null}]"#;
    for strict in [
        r#"["id","note"]"#,
        r#"["id","by.name","gone"]"#,
        r#"["by.gone"]"#,
    ] {
        let p = profile(&format!(r#"{{"keep":{strict}}}"#));
        assert!(render(input, &p).unwrap_err().starts_with("Missing field"));
    }
    let p = profile(
        r#"{"keep":["id","note?","by.name"],"rename":{"note":"text"},"transform":{"note":"upper"},"format":"compact"}"#,
    );
    let view = render(input, &p).unwrap();
    assert_eq!(
        view.text,
        r#"[{"id":1,"text":"X","by.name":"a"},{"id":2,"text":null,"by.name":null}]"#
    );
    assert!(view.warnings.is_empty());
    // An unmatched optional name is allowed, and never silent.
    let view = render(input, &profile(r#"{"keep":["id","noet?","by.x?"]}"#)).unwrap();
    assert_eq!(view.warnings.len(), 2);
    assert!(view.warnings[0].ends_with(r#"Did you mean "note"?"#));
    assert!(view.notes.ends_with(&view.warnings));
    // Leaving a field out, or keeping a sibling, takes the same mark.
    let doc = r#"{"rows":[{"id":1,"x":2},{"id":3}],"next":null}"#;
    let p = profile(r#"{"rows":"/rows","remove":["x?"],"retain":["next","error?"]}"#);
    assert_eq!(
        render(doc, &p).unwrap().text,
        r#"{"records":[{"id":1},{"id":3}],"retained":{"error":null,"next":null}}"#
    );
    assert!(render(doc, &profile(r#"{"rows":"/rows","remove":["x"]}"#)).is_err());
    for clash in [
        r#"{"keep":["a","a?"]}"#,
        r#"{"keep":["a?"],"remove":["a"]}"#,
    ] {
        assert!(validate(&profile(clash)).is_err(), "{clash}");
    }
}

#[test]
fn a_guarded_view_notices_signals_beside_a_nested_field() {
    let input = r#"[{"status":{"phase":"up","error":"disk"}}]"#;
    let p = profile(r#"{"keep":["status.phase"]}"#);
    assert_eq!(render(input, &p).unwrap().omitted, ["/*/status/error"]);
    assert!(super::preview_guarded(input, &p).is_err());
    assert!(super::preview_guarded(&input.replace(r#""disk""#, "null"), &p).is_ok());
}

#[test]
fn conditions_pick_records_and_never_guess() {
    let input = r#"[{"id":1,"state":"open","n":7,"tags":[{"k":"a","only":0},{"k":"b"}]},
        {"id":2,"state":"null","n":70,"tags":[],"extra":"x"},{"id":3,"state":null,"n":7,"tags":[{"k":"a"}],"meta":{}}]"#;
    let ids = |wheres: &[&str], keep: &str| {
        let p = Profile {
            wheres: wheres.iter().map(ToString::to_string).collect(),
            keep: vec![keep.into()],
            format: "compact".into(),
            ..Profile::default()
        };
        render(input, &p)
    };
    for (wheres, expected) in [
        (&["state=open"][..], "1"),
        (&["state==open"], "1"),
        (&["state!=open"], "2,3"),
        // Quotes ask for text. Without them, null means no value.
        (&[r#"state="null""#], "2"),
        (&["state=null"], "3"),
        (&["state!=null"], "1,2"),
        // Any entry with a value counts, and so does an object or a list.
        (&["tags.k!=null"], "1,3"),
        (&["tags.k=null"], "2"),
        (&["tags!=null"], "1,2,3"),
        (&["tags.only!=null"], "1"),
        (&["tags.only=null"], "2,3"),
        (&["meta!=null"], "3"),
        (&["n=7"], "1,3"),
        (&[r#"n="7""#], ""),
        // A list matches if one of its entries does.
        (&["tags.k=b"], "1"),
        (&["tags.k!=a"], "2"),
        (&["n=7", "state!=open"], "3"),
        (&["n=7.0"], "1,3"),
        (&["n!=0.7e1"], "2"),
        // Only some records have it. Asking about null needs no ?.
        (&["extra!=null"], "2"),
        (&["extra=null"], "1,3"),
        (&["extra?=x"], "2"),
        (&["extra?!=x"], "1,3"),
        (&["state=opne"], ""),
    ] {
        let view = ids(wheres, "id").unwrap();
        let rows: Vec<Value> = serde_json::from_str(&view.text).unwrap();
        let found: Vec<_> = rows.iter().map(|r| r["id"].to_string()).collect();
        assert_eq!(found.join(","), expected, "{wheres:?}");
        let count = format!("{} of 3 records match.", rows.len());
        assert!(view.warnings.contains(&count), "{:?}", view.warnings);
    }
    // A renamed field must not look like a question that nothing answers.
    for (wheres, keep) in [
        (&["sate=open"][..], "id"),
        (&["state=opne"], "gone"),
        (&["sate?!=open"], "id"),
        (&["gone=null"], "id"),
        (&["extra=x"], "id"),
        // Nothing but nulls says nothing.
        (&["state=open"], "gone?"),
        (&["tags=a"], "id"),
        (&["n>7"], "id"),
        (&["=7"], "id"),
        (&[r#"state="open"#], "id"),
    ] {
        assert!(ids(wheres, keep).is_err(), "{wheres:?}");
    }
    // Numbers match by value, and long ones are never rounded.
    let equal = |raw: &str, wanted: &str| {
        let p = Profile {
            wheres: vec![format!("n={wanted}")],
            format: "compact".into(),
            ..Profile::default()
        };
        render(&format!(r#"[{{"n":{raw}}}]"#), &p).unwrap().text != "[]"
    };
    for (raw, wanted) in [
        ("23.0", "23"),
        ("100", "1e2"),
        ("1E+2", "100.0"),
        ("-0.50", "-5e-1"),
        ("0", "-0.0"),
        ("0e9", "0"),
        ("12345678901234567890", "12345678901234567890.0"),
        ("1e99999999999999999999", "1e99999999999999999999"),
    ] {
        assert!(equal(raw, wanted), "{raw} {wanted}");
        assert!(equal(wanted, raw), "{wanted} {raw}");
    }
    for (raw, wanted) in [
        ("12345678901234567890", "12345678901234567891"),
        ("0.1", "0.10000000000000001"),
        ("-1", "1"),
        ("10", "1"),
        ("1234", "01234"),
        ("0", "."),
        ("23", "23."),
        (r#""23.0""#, "23"),
    ] {
        assert!(!equal(raw, wanted), "{raw} {wanted}");
    }
    assert!(equal("0.50", ".5") && equal("-0.5", "-.5"));
    let one = Profile {
        wheres: vec!["id=1".into()],
        ..Profile::default()
    };
    assert!(render(r#"{"id":1}"#, &one).is_err());
    // A saved rule must never hide records that a reviewer cannot see.
    assert!(!serde_json::to_string(&one).unwrap().contains("where"));
    assert!(serde_json::from_str::<Profile>(r#"{"wheres":["id=1"]}"#).is_err());
}

#[test]
fn rules_without_a_list_of_kept_fields_name_the_row_and_the_rule() {
    let input = r#"[{"a":"x","b":2,"c":[1,2]},{"a":"y","b":4,"c":[]}]"#;
    let view = |rules: &str, input: &str| render(input, &profile(rules));
    // Every record has the field, so each rule applies and nothing stops.
    for (rules, expected) in [
        (
            r#"{"remove":["b"]}"#,
            r#"[{"a":"x","c":[1,2]},{"a":"y","c":[]}]"#,
        ),
        (
            r#"{"rename":{"b":"n"},"remove":["c"]}"#,
            r#"[{"a":"x","n":2},{"a":"y","n":4}]"#,
        ),
        (
            r#"{"transform":{"a":"upper","c":"length"}}"#,
            r#"[{"a":"X","b":2,"c":2},{"a":"Y","b":4,"c":0}]"#,
        ),
    ] {
        assert_eq!(view(rules, input).unwrap().text, expected, "{rules}");
    }
    // The second record lacks b. The error names that row and the rule.
    let short = r#"[{"a":"x","b":"z"},{"a":"y"}]"#;
    for (rules, rule) in [
        (r#"{"remove":["b"]}"#, 1),
        (r#"{"remove":["a"],"rename":{"b":"n"}}"#, 2),
        (r#"{"rename":{"a":"n"},"transform":{"b":"length"}}"#, 2),
    ] {
        let error = view(rules, short).unwrap_err();
        let wanted = format!("Missing field at row 2, rule {rule}.");
        assert!(error.starts_with(&wanted), "{rules}: {error}");
    }
    // A new name must not land on a field that is still there.
    let error = view(r#"{"rename":{"b":"a"}}"#, input).unwrap_err();
    assert!(error.starts_with("Name collision at row 1."), "{error}");
    assert!(view(r#"{"rename":{"b":"a"},"remove":["a"]}"#, input).is_ok());
    // Removing every field is an error. A record that never had one is not.
    let error = view(r#"{"remove":["a","b","c"]}"#, input).unwrap_err();
    assert!(
        error.starts_with("The selection removes every field at row 1."),
        "{error}"
    );
    assert_eq!(
        view(r#"{"remove":["a?"]}"#, "[{},{}]").unwrap().text,
        "[{},{}]"
    );
}

#[test]
fn a_path_through_a_list_can_be_counted_and_a_condition_names_its_row() {
    let input = r#"[{"id":1,"tags":[{"k":"a"},{"k":"b"}]},{"id":2,"tags":[]},{"id":3}]"#;
    let p =
        profile(r#"{"keep":["id","tags.k?"],"transform":{"tags.k":"length"},"format":"compact"}"#);
    assert_eq!(
        render(input, &p).unwrap().text,
        r#"[{"id":1,"tags.k":2},{"id":2,"tags.k":0},{"id":3,"tags.k":null}]"#
    );
    // The third record has no tags at all, and the error says so.
    let p = Profile {
        wheres: vec!["id!=0".into(), "tags.k=a".into()],
        ..Profile::default()
    };
    let error = render(input, &p).unwrap_err();
    assert_eq!(error, "Missing field at row 3, condition 2.");
}

#[test]
fn a_value_without_digits_is_never_the_number_zero() {
    let input = r#"[{"id":1,"n":0},{"id":2,"n":""},{"id":3,"n":"-"},{"id":4,"n":"e5"},{"id":5,"n":0.0},{"id":6,"n":1}]"#;
    for (wanted, expected) in [
        ("n=", "2"),
        ("n=-", "3"),
        ("n=e5", "4"),
        ("n=-e5", ""),
        ("n!=", "1,3,4,5,6"),
        // Zero still matches every way of writing it.
        ("n=0", "1,5"),
        ("n=-0.0", "1,5"),
        ("n=.0", "1,5"),
        ("n=0e5", "1,5"),
    ] {
        let p = Profile {
            wheres: vec![wanted.into()],
            keep: vec!["id".into()],
            format: "compact".into(),
            ..Profile::default()
        };
        let rows: Vec<Value> = serde_json::from_str(&render(input, &p).unwrap().text).unwrap();
        let found: Vec<_> = rows.iter().map(|r| r["id"].to_string()).collect();
        assert_eq!(found.join(","), expected, "{wanted}");
    }
}

#[test]
fn marked_text_from_windows_tools_is_read() {
    let json = r#"{"name":"Zoë 🦀"}"#;
    let wide = |s: &str| -> Vec<u8> { s.encode_utf16().flat_map(u16::to_le_bytes).collect() };
    for data in [
        json.into(),
        [b"\xef\xbb\xbf", json.as_bytes()].concat(),
        [b"\xef\xbb\xbf\xef\xbb\xbf", json.as_bytes()].concat(),
        [b"\xff\xfe".as_slice(), &wide(json)].concat(),
    ] {
        assert_eq!(text(data).as_deref(), Some(json));
    }
    assert_eq!(text(Vec::new()).as_deref(), Some(""));
    for bad in [
        b"\xff\xfe{".to_vec(),
        b"\xff\xfe\x00\xd8".to_vec(),
        b"\xff".to_vec(),
    ] {
        assert_eq!(text(bad), None);
    }
}
