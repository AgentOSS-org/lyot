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
    // A log line still says how much there is and what kind of change.
    assert_eq!(format!("{b:?}"), "Shape { paths: 101 }");
    let start = r#"Drift { count: 100, changes: [Change { kind: "added", .. }, "#;
    assert!(format!("{delta:?}").starts_with(start));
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
        // Nobody has it, and the ? says that this is fine.
        (&["gone?=x"], ""),
        (&["gone?=null", "state=open"], "1"),
        (&["gone?!=null"], ""),
        (&["gone?!=x"], "1,2,3"),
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
        (&["gone=null"], "id"),
        (&["extra=x"], "id"),
        // Nothing but nulls says nothing.
        (&["state=open"], "gone?"),
        (&["tags=a"], "id"),
        (&["n>seven"], "id"),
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
}

#[test]
fn saved_conditions_only_change_the_profiles_that_have_them() {
    // Every byte as 0.1.4 wrote it, so older clients still read these.
    let old = r#"{"format":"auto","rows":"/runs","keep":["id"],"remove":[],"retain":[],"rename":{},"transform":{},"tokenizer":"o200k_base","max_tokens":null}"#;
    let mut p: Profile = serde_json::from_str(old).unwrap();
    assert_eq!(serde_json::to_string(&p).unwrap(), old);
    p.wheres = vec!["state!=ok".into()];
    let text = serde_json::to_string(&p).unwrap();
    assert_eq!(text, old.replace("null}", r#"null,"where":["state!=ok"]}"#));
    assert_eq!(serde_json::from_str::<Profile>(&text).unwrap(), p);
    for bad in [
        r#"{"wheres":["id=1"]}"#,
        r#"{"where":"id=1"}"#,
        r#"{"where":null}"#,
        r#"{"where":["a=1"],"where":["b=1"]}"#,
    ] {
        assert!(serde_json::from_str::<Profile>(bad).is_err(), "{bad}");
    }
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

#[test]
fn a_schema_tells_every_kind_of_value_apart() {
    use super::contract::Shape;
    let shape = |s: &str| Shape::inspect(s).expect("valid shape");
    let seen = shape(
        r#"{"a":null,"b":true,"c":false,"d":7,"e":7.5,"f":"x","g":[],"h":{},"i":1e3,"j":1E3}"#,
    );
    let text = seen.canonical().expect("serialized");
    for (path, kind) in [
        ("/a", "null"),
        ("/b", "boolean"),
        ("/c", "boolean"),
        ("/d", "integer"),
        ("/e", "number"),
        ("/f", "string"),
        ("/g", "array"),
        ("/h", "object"),
        ("/i", "number"),
        ("/j", "number"),
    ] {
        let field = format!(r#""{path}":{{"types":["{kind}"],"required":true}}"#);
        assert!(text.contains(&field), "{path} is not {kind} in {text}");
    }
    // A number that turns into null, or a flag into a number, is a change.
    let before = shape(r#"[{"n":1,"ok":true}]"#);
    for (sample, changes) in [
        (r#"[{"n":2,"ok":false}]"#, 0),
        (r#"[{"n":null,"ok":true}]"#, 1),
        (r#"[{"n":1,"ok":1.5}]"#, 1),
        (r#"[{"n":1,"ok":null}]"#, 1),
    ] {
        assert_eq!(before.diff(&shape(sample)).count, changes, "{sample}");
    }
}

#[test]
fn schema_limits_sit_exactly_where_they_say() {
    use super::contract::Shape;
    const LIMIT: &str = "Schema exceeds inspection limits. Use a smaller, representative input. No partial schema was accepted.";
    let refused = |input: &str| Shape::inspect(input).err().unwrap_or_default();
    let fields = |count: usize, width: usize| {
        let all: Vec<String> = (0..count).map(|n| format!(r#""{n:0width$}":0"#)).collect();
        format!("{{{}}}", all.join(","))
    };

    // Work: the path lengths of all values add up to 8 MiB at most. A list
    // under a key of 2110 bytes costs 2111 and each item 2113, so 3969 items
    // come to exactly 8 MiB.
    let list = |items: usize| {
        format!(
            r#"{{"{}":[{}]}}"#,
            "k".repeat(2110),
            vec!["0"; items].join(",")
        )
    };
    assert_eq!(refused(&list(3969)), "");
    assert_eq!(refused(&list(3970)), LIMIT);

    // One path: 4096 bytes at most.
    let nested = |inner: usize| {
        format!(
            r#"{{"{}":{{"{}":0}}}}"#,
            "a".repeat(4000),
            "b".repeat(inner)
        )
    };
    assert_eq!(refused(&nested(94)), "");
    assert_eq!(refused(&nested(95)), LIMIT);

    // One key: 4096 bytes at most. At that length its path is a byte too long.
    assert_eq!(refused(&fields(1, 4096)), LIMIT);
    assert!(refused(&fields(1, 4097)).starts_with("Unsupported field name"));

    // A long list has one path, however many values it holds.
    assert_eq!(refused(&format!("[{}]", vec!["0"; 70_000].join(","))), "");

    // The distinct paths: 128 KiB at most, counted as each one is first seen.
    // 32 paths of 4096 bytes are exactly that, so reading goes on to the
    // field that no schema may hold. One more path stops it before that.
    let wide = |count: usize| {
        format!(
            "{}{}",
            fields(count, 4095).trim_end_matches('}'),
            r#","z\u0001":0}"#
        )
    };
    assert!(refused(&wide(32)).starts_with("Unsupported field name"));
    assert_eq!(refused(&wide(33)), LIMIT);

    // 2048 paths at most: the document and 2047 fields.
    assert_eq!(refused(&fields(2047, 4)), "");
    assert_eq!(refused(&fields(2048, 4)), LIMIT);

    // The written schema: 128 KiB at most, even when its paths are short.
    assert_eq!(refused(&fields(1000, 30)), "");
    assert_eq!(refused(&fields(2000, 30)), LIMIT);
    // 621 fields of 169 bytes are written as exactly 128 KiB. A byte more in
    // one name is too much.
    let exact = Shape::inspect(&fields(621, 169)).expect("a schema at the limit");
    assert_eq!(exact.canonical().map(|text| text.len()), Ok(128 * 1024));
    let over = format!(
        r#"{},"{}":0}}"#,
        fields(620, 169).trim_end_matches('}'),
        "z".repeat(170)
    );
    assert_eq!(refused(&over), LIMIT);
}

#[test]
fn a_stored_schema_is_refused_without_its_root_or_with_too_many_paths() {
    use super::contract::Shape;
    let field = r#"{"types":["string"],"required":true}"#;
    let stored = |paths: usize, root: bool| {
        let mut all: Vec<String> = (0..paths).map(|n| format!(r#""/{n}":{field}"#)).collect();
        if root {
            all.push(format!(r#""":{field}"#));
        }
        let shape: Shape = serde_json::from_str(&format!("{{{}}}", all.join(","))).expect("shape");
        shape.canonical().is_ok()
    };
    assert!(stored(1, true));
    // The entry for the document itself is what every other path hangs on.
    assert!(!stored(1, false));
    assert!(!stored(0, false));
    // 2048 paths at most, the document among them.
    assert!(stored(2047, true));
    assert!(!stored(2048, true));
}

#[test]
fn a_schema_report_with_long_paths_is_cut_short() {
    use super::contract::Shape;
    let shape = |s: &str| Shape::inspect(s).expect("valid shape");
    let before = shape(&format!(
        r#"{{"{}":1,"{}":1,"{}":1}}"#,
        "a".repeat(2000),
        "b".repeat(2000),
        "c".repeat(2000)
    ));
    let after = shape("{}");
    let delta = before.diff(&after);
    // Three fields are gone. Two paths fit in the 4096 bytes of a report.
    assert_eq!(
        (delta.count, delta.changes.len(), delta.truncated),
        (3, 2, true)
    );
}

const REJECT: &str = "Unsafe repair. Require one missing selected scalar and one new field of the same type in every row. Inspect schema diff and the saved profile.";

#[test]
fn a_rename_repair_is_refused_unless_every_guard_passes() {
    use super::contract::Shape;
    let rows =
        |field: &str| Shape::inspect(&json!([{"id": 1, field: "a"}]).to_string()).expect("shape");
    let (old, new) = (rows("name"), rows("title"));
    let saved = profile(r#"{"keep":["id","name"],"format":"table"}"#);
    let (_, fixed) = old
        .rename(&new, &saved, "name", "title")
        .expect("a safe rename");
    assert_eq!(fixed.keep, ["id", "title"]);

    for fmt in ["auto", "chat"] {
        let saved = format!(r#"{{"keep":["id","name"],"format":"{fmt}"}}"#);
        let result = old.rename(&new, &profile(&saved), "name", "title");
        assert_eq!(
            result.err().as_deref(),
            Some(super::contract::UNFIXED),
            "format {fmt}"
        );
    }

    // Each profile breaks one rule and is fine otherwise.
    for (why, saved) in [
        ("no kept fields", r#"{"format":"table"}"#),
        (
            "the old field is not kept",
            r#"{"keep":["id"],"format":"table"}"#,
        ),
        (
            "the new field is kept already",
            r#"{"keep":["id","name","title"],"format":"table"}"#,
        ),
        (
            "the new field is removed",
            r#"{"keep":["id","name"],"remove":["title"],"format":"table"}"#,
        ),
        (
            "the new field has a new name",
            r#"{"keep":["id","name"],"rename":{"title":"t"},"format":"table"}"#,
        ),
        (
            "the new field is shortened",
            r#"{"keep":["id","name"],"transform":{"title":"length"},"format":"table"}"#,
        ),
    ] {
        let result = old.rename(&new, &profile(saved), "name", "title");
        assert_eq!(result.err().as_deref(), Some(REJECT), "{why}");
    }

    // So does each name that no profile may hold.
    let long = "n".repeat(257);
    let kept = profile(&json!({"keep": ["id", long], "format": "table"}).to_string());
    for (why, old, new, saved, from, to) in [
        ("an empty new name", &old, &rows(""), &saved, "name", ""),
        (
            "a long new name",
            &old,
            &rows(&long),
            &saved,
            "name",
            long.as_str(),
        ),
        (
            "a long old name",
            &rows(&long),
            &new,
            &kept,
            long.as_str(),
            "title",
        ),
    ] {
        let result = old.rename(new, saved, from, to);
        assert_eq!(result.err().as_deref(), Some(REJECT), "{why}");
    }
}

#[test]
fn a_rename_repair_needs_one_required_plain_value_before_and_after() {
    use super::contract::Shape;
    let shape = |doc: &Value| Shape::inspect(&doc.to_string()).expect("shape");
    let saved = profile(r#"{"keep":["id","name"],"format":"table"}"#);
    let repair = |old: &Value, new: &Value| {
        let fixed = shape(old).rename(&shape(new), &saved, "name", "title");
        fixed.map(|(_, profile)| profile.keep.join(","))
    };

    // The record can be the whole document or each item of a list.
    for (old, new) in [
        (json!({"id":1,"name":"a"}), json!({"id":1,"title":"a"})),
        (json!([{"id":1,"name":"a"}]), json!([{"id":1,"title":"a"}])),
        (json!([{"id":1,"name":7}]), json!([{"id":1,"title":8}])),
    ] {
        assert_eq!(repair(&old, &new).as_deref(), Ok("id,title"), "{old}");
    }

    for (why, old, new) in [
        (
            "the old field was optional",
            json!([{"id":1,"name":"a"},{"id":2}]),
            json!([{"id":1,"title":"a"},{"id":2,"title":"b"}]),
        ),
        (
            "the new field is optional",
            json!([{"id":1,"name":"a"},{"id":2,"name":"b"}]),
            json!([{"id":1,"title":"a"},{"id":2}]),
        ),
        (
            "two kinds of value",
            json!([{"id":1,"name":"a"},{"id":2,"name":1}]),
            json!([{"id":1,"title":"a"},{"id":2,"title":1}]),
        ),
        (
            "another kind of value",
            json!([{"id":1,"name":"a"}]),
            json!([{"id":1,"title":1}]),
        ),
        (
            "an empty value",
            json!([{"id":1,"name":null}]),
            json!([{"id":1,"title":null}]),
        ),
        (
            "a list",
            json!([{"id":1,"name":[]}]),
            json!([{"id":1,"title":[]}]),
        ),
        (
            "a record",
            json!([{"id":1,"name":{}}]),
            json!([{"id":1,"title":{}}]),
        ),
        (
            "the new field was there before, so one was only dropped",
            json!([{"id":1,"name":"a","title":"b"}]),
            json!([{"id":1,"title":"b"}]),
        ),
        (
            "the old field is still there",
            json!([{"id":1,"name":"a"}]),
            json!([{"id":1,"name":"a","title":"a"}]),
        ),
        (
            "rows that are not all records",
            json!([{"id":1,"name":"a"},5]),
            json!([{"id":1,"title":"a"},5]),
        ),
    ] {
        assert_eq!(repair(&old, &new).err().as_deref(), Some(REJECT), "{why}");
    }

    // A name of 256 bytes is the longest that a profile may hold.
    let long = "n".repeat(256);
    let rows = |field: &str| shape(&json!([{"id": 1, field: "a"}]));
    let kept = profile(&json!({"keep": ["id", long], "format": "table"}).to_string());
    assert!(
        rows("name")
            .rename(&rows(&long), &saved, "name", &long)
            .is_ok()
    );
    assert!(
        rows(&long)
            .rename(&rows("title"), &kept, &long, "title")
            .is_ok()
    );
}

#[test]
fn the_list_of_fields_stops_exactly_at_its_limits() {
    const NOTE: &str = "Field inventory reached its safety limit and is incomplete. The view itself was not truncated.";
    let compact = profile(r#"{"format":"compact"}"#);
    let cut = |input: &str| {
        let view = render(input, &compact).expect("a view");
        view.notes.iter().any(|note| note == NOTE)
    };
    let fields = |count: usize, width: usize| {
        let all: Vec<String> = (0..count).map(|n| format!(r#""{n:0width$}":0"#)).collect();
        format!("{{{}}}", all.join(","))
    };

    // Work: the path lengths of all values add up to 8 MiB at most. A list
    // under a key of 2110 bytes costs 2111 and each item 2113, so 3969 items
    // come to exactly 8 MiB.
    let list = |items: usize| {
        format!(
            r#"{{"{}":[{}]}}"#,
            "k".repeat(2110),
            vec!["0"; items].join(",")
        )
    };
    assert!(!cut(&list(3969)));
    assert!(cut(&list(3970)));

    // One path: 4096 bytes at most.
    assert!(!cut(&fields(1, 4095)));
    assert!(cut(&fields(1, 4096)));

    // 2048 fields are listed. The next one is not looked at.
    assert!(!cut(&fields(2048, 4)));
    assert!(cut(&fields(2049, 4)));

    // 128 KiB of paths are listed: 32 of 4096 bytes. The next is not.
    assert!(!cut(&fields(32, 4095)));
    assert!(cut(&fields(33, 4095)));

    // A guarded view refuses to print what it could not list.
    assert!(super::preview_guarded(&fields(2048, 4), &compact).is_ok());
    assert!(super::preview_guarded(&fields(2049, 4), &compact).is_err());
}

#[test]
fn a_guarded_view_notices_signals_in_what_a_rule_leaves_out() {
    // A removed field is left out, and so is everything that a length
    // counted. A field of the same name further in is still printed.
    let input = r#"[{"id":1,"error":"disk","tags":[{"warning":"hot"}],"job":{"error":"none"}}]"#;
    let quiet = input.replace(r#""disk""#, "null").replace(r#""hot""#, "[]");
    for (rules, omitted) in [
        (r#"{"remove":["error"]}"#, "/*/error"),
        (r#"{"transform":{"tags":"length"}}"#, "/*/tags/*/warning"),
        (
            r#"{"keep":["id","error","tags","job"],"transform":{"tags":"length"}}"#,
            "/*/tags/*/warning",
        ),
    ] {
        let p = profile(rules);
        assert_eq!(render(input, &p).unwrap().omitted, [omitted], "{rules}");
        assert!(super::preview_guarded(input, &p).is_err(), "{rules}");
        assert!(super::preview_guarded(&quiet, &p).is_ok(), "{rules}");
    }
}

#[test]
fn every_signal_name_is_noticed_when_its_field_is_hidden() {
    let p = profile(r#"{"keep":["id"]}"#);
    let noticed = |name: &str, value: &str| {
        let input = format!(r#"[{{"id":1,"{name}":{value}}}]"#);
        super::preview_guarded(&input, &p).is_err()
    };
    for name in ["warning", "warnings", "error", "errors", "Errors"] {
        assert!(noticed(name, r#""x""#) && noticed(name, "[1]"), "{name}");
        assert!(!noticed(name, "[]") && !noticed(name, "null"), "{name}");
    }
    for name in [
        "has_more",
        "hasmore",
        "has_next_page",
        "hasnextpage",
        "hasMore",
    ] {
        assert!(noticed(name, "true"), "{name}");
        assert!(!noticed(name, "false") && !noticed(name, "null"), "{name}");
    }
    for name in [
        "next_cursor",
        "nextcursor",
        "next_page",
        "nextpage",
        "nextpagetoken",
        "next_page_token",
        "nextPageToken",
    ] {
        assert!(noticed(name, r#""abc""#) && noticed(name, "2"), "{name}");
        assert!(!noticed(name, "null"), "{name}");
    }
    // Any other hidden field is only left out.
    assert!(!noticed("status", r#""x""#));
}

#[test]
fn empty_values_are_listed_and_the_document_itself_is_not() {
    let compact = profile(r#"{"format":"compact"}"#);
    let fields = |input: &str| render(input, &compact).expect("a view").fields;
    assert_eq!(fields(r#"{"a":{},"b":[],"c":null}"#), ["/a", "/b", "/c"]);
    for whole in ["{}", "[]"] {
        assert!(fields(whole).is_empty(), "{whole}");
    }
}

/// What a guarded filter says when this sample replaces the learned one.
fn drift(before: &Value, after: &Value) -> String {
    let known = super::contract::Shape::inspect(&before.to_string()).expect("shape");
    let error = super::guarded(&after.to_string(), &Profile::default(), Some(&known)).unwrap_err();
    let hidden = super::present(&after.to_string(), &Profile::default(), Some(&known), false);
    let hidden = hidden.unwrap_err();
    assert!(hidden.ends_with("). Output withheld."), "{hidden}");
    assert!(!error.contains("secret-value"), "{error}");
    error
}

#[test]
fn drift_names_new_fields_and_likely_renames() {
    let old = json!({"checks":[{"name":"secret-value","result":"x"}]});
    for (row, said) in [
        (
            json!({"name":"a","results":"x"}),
            r#"(2 changes): missing "checks.result"; new "checks.results". Did you mean "checks.results"? Output"#,
        ),
        (
            json!({"name":"a","outcome":"secret-value"}),
            r#"missing "checks.result"; new "checks.outcome". Output"#,
        ),
        (
            json!({"nmae":"a","results":"x"}),
            r#"Did you mean "checks.nmae" for "checks.name", "checks.results" for "checks.result"? Output"#,
        ),
        // It moved. Whatever is inside a new field is not counted again.
        (
            json!({"name":"a","meta":{"result":"x","by":["y"]}}),
            r#"new "checks.meta". Did you mean "checks.meta.result"? Output"#,
        ),
        (
            json!({"name":"a","result":"x","extra":1}),
            r#"(1 change): new "checks.extra". Output"#,
        ),
        // Long and secret names are only counted.
        (
            json!({"name":"a","result":"x",("a_very_long_name_".repeat(5)):1,"api_token":1}),
            "(2 changes): 2 new. Output",
        ),
        (
            json!({"name":"a","result":"x","api_token":1,"b":1}),
            r#"new "checks.b" and 1 more. Output"#,
        ),
    ] {
        let text = drift(&old, &json!({"checks":[row]}));
        assert!(text.contains(said), "{text}");
    }
}

#[test]
fn drift_never_lists_entries_keyed_by_data() {
    let user = |name: &str| (name.to_owned(), json!({"plan":1,"seats":2}));
    let users = |names: &[&str]| {
        let entries: serde_json::Map<_, _> = names.iter().map(|n| user(n)).collect();
        json!({"users": entries, "total": 1})
    };
    let text = drift(
        &users(&["ann", "bob"]),
        &users(&["ann", "bob", "secret-value"]),
    );
    assert!(text.contains("(3 changes): 3 new."), "{text}");
    let text = drift(&json!({"total":1}), &users(&["ann", "bob"]));
    assert!(
        text.contains(r#"new "users"."#) && !text.contains("ann"),
        "{text}"
    );
}

#[test]
fn drift_stays_short_whatever_changed() {
    let wide = |prefix: &str| {
        let fields = (0..900).map(|i| (format!("{prefix}{i:03}"), json!({"x": 1})));
        Value::Object(fields.collect())
    };
    let text = drift(&json!([{"a": wide("old")}]), &json!([{"a": 1, "b": 2}]));
    assert!(text.len() < 300, "{text}");
    let text = drift(&json!([{"id": 1}]), &json!([wide("new_field_")]));
    assert!(text.len() < 300, "{text}");
}

#[test]
fn an_optional_condition_may_ask_for_what_no_record_has() {
    let pod = |name: &str| {
        json!({"metadata":{"name":name},
            "status":{"containerStatuses":[{"state":{"running":{"startedAt":"x"}}}]}})
    };
    let input = json!({"items":[pod("a"), pod("b")]}).to_string();
    let field = "status.containerStatuses.state.waiting.reason";
    let ask = |field: &str| {
        let wanted = format!("{field}=CrashLoopBackOff");
        let p = json!({"rows":"/items","keep":["metadata.name"],"where":[wanted]});
        render(&input, &profile(&p.to_string()))
    };
    let view = ask(&format!("{field}?")).unwrap();
    assert_eq!(view.text, "[]");
    let notes = view.warnings.join(" ");
    assert!(notes.contains("0 of 2 records match."), "{notes}");
    assert!(notes.contains("reads it as null"), "{notes}");
    // Without the mark, a renamed field still stops. A typo gets a hint.
    assert!(ask(field).unwrap_err().starts_with("Missing field"));
    let typo = ask("metadata.nmae?").unwrap().warnings.join(" ");
    assert!(typo.contains(r#"Did you mean "metadata.name"?"#), "{typo}");
}

#[test]
fn a_shape_knows_which_views_it_can_serve() {
    let doc = json!({"runs":[{"id":1,"a.b":2,"user":{"login":"x"},"tags":[{"k":"a"}]}]});
    let shape = super::contract::Shape::inspect(&doc.to_string()).unwrap();
    for (view, fits) in [
        ("{}", true),
        (
            r#"{"rows":"/runs","keep":["id","a.b","user.login","tags.k"]}"#,
            true,
        ),
        (
            r#"{"rows":"/runs","keep":["id","gone?"],"where":["tags.k!=b"]}"#,
            true,
        ),
        (r#"{"rows":"/runs/0","keep":["id"]}"#, true),
        (r#"{"rows":"/runs","keep":["user.name"]}"#, false),
        (r#"{"rows":"/runs","where":["gone=1"]}"#, false),
        (r#"{"rows":"/runs","remove":["gone"]}"#, false),
        (r#"{"rows":"/jobs","keep":["id"]}"#, false),
    ] {
        assert_eq!(shape.serves(&profile(view)), fits, "{view}");
    }
}

#[test]
fn exact_numeric_comparisons_handle_extreme_exponents_and_ids() {
    for (value, condition) in [
        ("0e9223372036854775808", "x=0"),
        (
            "-0e9999999999999999999999999999999999999999999999999",
            "x=0",
        ),
        ("1e-9223372036854775808", "x=0.1e-9223372036854775807"),
        ("9007199254740993", "x>9007199254740992"),
        ("-1.0001", "x<-1"),
        ("0", "x>=-0.0"),
        ("7.5e2", "x<=750"),
    ] {
        let input = format!(r#"[{{"x":{value}}}]"#);
        let p = Profile {
            wheres: vec![condition.into()],
            format: "compact".into(),
            ..Profile::default()
        };
        assert_eq!(render(&input, &p).unwrap().text, input, "{condition}");
    }
    for bad in ["x>=abc", "a!=b OR x>3", "a=x||b=1", "n>"] {
        let p = Profile {
            wheres: vec![bad.into()],
            ..Profile::default()
        };
        assert!(validate(&p).is_err(), "{bad}");
    }
}

#[test]
fn guard_checks_each_signal_occurrence_and_actual_retained_name() {
    for (input, rules, field) in [
        (
            "{\"error\":{\"message\":\"first\"}}\n{\"error\":\"backend down\"}",
            r#"{"keep":["error.message?"]}"#,
            "error",
        ),
        (
            r#"[{"id":1,"errors":[{"message":"first"},{"code":5}]}]"#,
            r#"{"keep":["id","errors.message?"]}"#,
            "errors",
        ),
        (
            r#"[{"id":1,"has_more":true}]"#,
            r#"{"keep":["id","has_more.value?"]}"#,
            "has_more",
        ),
        (
            r#"{"items":[{"id":1}],"error":"failed","error?":false}"#,
            r#"{"rows":"/items","keep":["id"],"retain":["error?"]}"#,
            "error",
        ),
        (
            r#"[{"id":1,"error":null},{"id":2,"error":"failed"}]"#,
            r#"{"where":["id=1"],"keep":["id","error"]}"#,
            "error",
        ),
        (
            r#"[{"id":1},{"id":2,"error":"failed"}]"#,
            r#"{"limit":1}"#,
            "error",
        ),
    ] {
        let p = profile(rules);
        let err = super::preview_guarded(input, &p).unwrap_err();
        assert!(
            err.starts_with(super::HIDES) && err.contains(field),
            "{err}"
        );
        assert!(!err.contains("backend down"));
    }
    let collision = r#"{"items":[{"id":1}],"error":"failed","error?":false}"#;
    let p = profile(r#"{"rows":"/items","keep":["id"],"retain":["error?"]}"#);
    assert_eq!(render(collision, &p).unwrap().omitted, ["/error"]);
    let ok = profile(r#"{"keep":["error.message?"]}"#);
    assert!(super::preview_guarded(r#"[{"error":{"message":"first"}}]"#, &ok).is_ok());
}

#[test]
fn exact_text_remains_distinct_from_numbers_and_booleans() {
    let p = profile(r#"{"format":"compact","where":["n=10","flag=true"]}"#);
    assert_eq!(
        render(r#"[{"n":"10.0","flag":"TRUE"}]"#, &p).unwrap().text,
        "[]"
    );
    let csv = "n,flag\n10.0,TRUE\n10,true\n";
    assert_eq!(
        render(csv, &p).unwrap().text,
        r#"[{"flag":"TRUE","n":"10.0"},{"flag":"true","n":"10"}]"#
    );
    let quoted = profile(r#"{"format":"compact","where":["n=\"10\""]}"#);
    assert_eq!(
        render(csv, &quoted).unwrap().text,
        r#"[{"flag":"true","n":"10"}]"#
    );
}

#[test]
fn query_rules_round_trip_and_validate_past_the_limit() {
    let p = profile(
        r#"{"input_format":"json","sort":"rank:desc","limit":1,"where":["rank>=1","email~@example.org"],"keep":["id"]}"#,
    );
    assert_eq!(
        p,
        serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap()
    );
    let data = r#"[{"id":1,"rank":2,"email":"a@example.org"},{"id":2,"rank":10,"email":"b@example.org"},{"id":3,"rank":10.0,"email":"c@example.org"}]"#;
    let view = render(data, &p).unwrap();
    assert_eq!(view.text, r#"[{"id":2}]"#);
    assert!(view.warnings.iter().any(|s| s.contains("1 of 3 matched")));
    assert!(render(&data.replace("\"id\":1", "\"uid\":1"), &p).is_err());
    let count = Profile { count: true, ..p };
    assert_eq!(render(data, &count).unwrap().text, "3");
    let keys = profile(r#"{"keys":true}"#);
    let out = render(r#"[{"a":{"z":"hidden"}},{"b":[{"c":true}]}]"#, &keys).unwrap();
    assert_eq!(out.text, r#"["a.z","b.c"]"#);
}
