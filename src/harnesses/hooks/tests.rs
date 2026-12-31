use super::*;
use crate::harnesses::{ALL, Options, by_id};
use serde_json::json;

const BIN: &str = "/opt/bin/lyot";

fn options() -> Options {
    Options {
        min_tokens: 2500,
        cache_hours: 1,
        bin: BIN.into(),
    }
}

fn claude() -> (&'static Layout, Vec<String>) {
    let claude = by_id("claude").unwrap();
    (
        claude.layout(false).unwrap(),
        claude.commands(false, &options()),
    )
}

/// Every agent whose settings Lyot edits, in both kinds of file.
fn layouts() -> Vec<(&'static str, bool, &'static Layout, Vec<String>)> {
    let mut all = Vec::new();
    for h in ALL {
        for project in [false, true] {
            if let Some(layout) = h.layout(project) {
                all.push((h.id, project, layout, h.commands(project, &options())));
            }
        }
    }
    all
}

fn json(text: &str) -> Value {
    // The files can have comments and commas at the end.
    edit::parse(text).unwrap().plain()
}

/// Settings of this agent with hooks of somebody else, one of them in the group that Lyot would use.
fn busy(layout: &Layout) -> String {
    let theirs = |command: &str| json!({"type": "command", "command": command, "timeout": 60});
    let mut events = serde_json::Map::new();
    for slot in layout.slots {
        let list = if layout.flat {
            json!([theirs("rtk hook claude"), theirs("audit --with lyot")])
        } else {
            json!([
                {"matcher": slot.matcher, "hooks": [theirs("rtk hook claude"), theirs("audit --with lyot")]},
                {"matcher": "Edit", "hooks": [theirs("fmt")]},
            ])
        };
        events.insert(slot.event.into(), list);
    }
    events.insert("Stop".into(), json!([{"hooks": [theirs("say done")]}]));
    let all = layout.inside.iter().rev().fold(
        Value::Object(events),
        |inner, key| json!({ *key: inner, "theme": "dark" }),
    );
    let mut text = serde_json::to_string_pretty(&all).unwrap();
    if layout.version {
        text = text.replacen('{', "{\n  \"version\": 1,", 1);
    }
    text + "\n"
}

#[test]
fn every_agent_gets_its_hooks_in_and_out_without_a_trace() {
    for (id, project, layout, commands) in layouts() {
        let pretty = busy(layout);
        let minified = json(&pretty).to_string();
        for before in [
            pretty.clone(),
            minified,
            pretty.replace('\n', "\r\n"),
            pretty.replace("  ", "\t"),
            pretty.trim_end().to_owned(),
        ] {
            let there = layout.install(&before, &commands).unwrap();
            let (found, others) = layout.find(&there).unwrap();
            let (none, others_before) = layout.find(&before).unwrap();
            assert!(none.is_empty(), "{id}");
            assert_eq!(others, others_before, "{id} lost a hook of somebody else");
            assert_eq!(found.len(), layout.slots.len(), "{id} project={project}");
            assert!(layout.missing(&found).is_empty(), "{id}");
            // Once more changes nothing.
            assert_eq!(layout.install(&there, &commands).unwrap(), there, "{id}");
            assert_eq!(
                layout.uninstall(&there).unwrap(),
                before,
                "{id} project={project}"
            );
        }
    }
}

#[test]
fn an_empty_file_ends_up_bare_again() {
    for (id, _, layout, commands) in layouts() {
        for before in ["", "\n", "{}", "{}\n", "{\n}\n"] {
            let there = layout.install(before, &commands).unwrap();
            assert_eq!(layout.find(&there).unwrap().0.len(), layout.slots.len());
            assert!(!layout.bare(&there), "{id}");
            let after = layout.uninstall(&there).unwrap();
            assert!(layout.bare(&after), "{id}: {after}");
        }
    }
}

#[test]
fn a_hook_in_a_group_with_others_leaves_alone() {
    // Lyot 0.2 removed the whole group, and with it every hook that somebody had put there.
    let (layout, commands) = claude();
    let text = r#"{"hooks":{"PostToolUse":[{"matcher":"Bash|mcp__.*","hooks":[
        {"type":"command","command":"first"},
        {"type":"command","command":"/old/lyot hook claude --min-tokens 3000","timeout":10},
        {"type":"command","command":"last"}]}]}}"#;
    let after = json(&layout.uninstall(text).unwrap());
    let left = &after["hooks"]["PostToolUse"][0]["hooks"];
    assert_eq!(left.as_array().unwrap().len(), 2);
    assert_eq!(left[0]["command"], "first");
    assert_eq!(left[1]["command"], "last");

    // An update only changes the command, in its place.
    let wide = text.replace("Bash|mcp__.*", "*");
    let updated = layout.install(&wide, &commands).unwrap();
    assert_eq!(
        updated,
        wide.replace("/old/lyot hook claude --min-tokens 3000", &commands[0])
    );
}

#[test]
fn a_hook_that_runs_for_too_little_is_replaced() {
    let (layout, commands) = claude();
    let text = r#"{"hooks":{"PostToolUse":[{"matcher":"Edit","hooks":[
        {"type":"command","command":"theirs"},
        {"type":"command","command":"/opt/bin/lyot hook claude"}]}]}}"#;
    let now = layout.install(text, &commands).unwrap();
    let (found, others) = layout.find(&now).unwrap();
    assert_eq!((found.len(), others), (1, 1));
    assert_eq!(
        found[0].matcher.as_deref(),
        Some("Bash|PowerShell|mcp__.*"),
        "{now}"
    );
}

#[test]
fn several_hooks_of_lyots_become_one() {
    let (layout, commands) = claude();
    let one = r#"{"matcher":"*","hooks":[{"type":"command","command":"lyot hook claude"}]}"#;
    let text = format!(r#"{{"hooks":{{"PostToolUse":[{one},{one},{one}]}}}}"#);
    let now = layout.install(&text, &commands).unwrap();
    assert_eq!(layout.find(&now).unwrap().0.len(), 1);
    assert_eq!(json(&layout.uninstall(&text).unwrap()), json!({}));
}

#[test]
fn only_exact_commands_are_lyots() {
    for ours in [
        "lyot hook claude",
        "/opt/bin/lyot hook claude --min-tokens 3000 --cache-hours 2",
        "/opt/bin/lyot hook claude --min-tokens=3000 --workspace demo",
        "'/a folder/lyot' hook run codex pre",
        "C:/tools/lyot.exe hook run cursor post",
    ] {
        assert!(own(ours).is_some(), "{ours}");
    }
    for theirs in [
        "",
        "lyot",
        "lyot hook",
        "lyot hook status",
        "lyot hook run codex",
        "lyot hook run codex later",
        "lyot hook claude | tee log",
        "lyot hook claude && notify",
        "lyot hook claude; true",
        "lyot hook claude > log",
        "lyot hook claude --tee log",
        "lyot hook claude extra",
        "lyot hook claude --min-tokens",
        "LYOT_ROUTES={} lyot hook claude",
        "timeout 5 lyot hook claude",
        "rtk hook claude",
        "tokf hook claude --not-lyot",
        "audit --with lyot hook claude",
        "/home/lyot/bin/guard hook claude",
        "/opt/lyot/other hook claude",
        "lyot-extra hook claude",
        "my-lyot hook claude",
        "$(which lyot) hook claude",
        "lyot hook claude `id`",
    ] {
        assert_eq!(own(theirs), None, "{theirs}");
        // And it survives both ways.
        let (layout, commands) = claude();
        let hook = json!({"type": "command", "command": theirs});
        let text = json!({"hooks": {"PostToolUse": [{"matcher": "Bash", "hooks": [hook]}]}});
        let text = text.to_string();
        assert_eq!(layout.uninstall(&text).unwrap(), text, "{theirs}");
        let there = layout.install(&text, &commands).unwrap();
        assert_eq!(layout.uninstall(&there).unwrap(), text, "{theirs}");
    }
}

#[test]
fn a_hook_of_another_type_is_not_lyots() {
    let (layout, _) = claude();
    let text =
        r#"{"hooks":{"PostToolUse":[{"hooks":[{"type":"prompt","command":"lyot hook claude"}]}]}}"#;
    assert_eq!(layout.uninstall(text).unwrap(), text);
}

#[test]
fn comments_and_loose_commas_survive() {
    let (layout, commands) = claude();
    let text = "// mine\n{\n  \"theme\": \"dark\", // keep\n  /* hooks */\n  \"hooks\": {\n    \"PostToolUse\": [\n      {\"matcher\": \"Bash\", \"hooks\": [{\"command\": \"theirs\",},],}, // last\n    ],\n  },\n}\n";
    let there = layout.install(text, &commands).unwrap();
    for part in ["// mine", "// keep", "/* hooks */", "// last"] {
        assert!(there.contains(part), "{part} got lost in {there}");
    }
    assert_eq!(layout.uninstall(&there).unwrap(), text);
}

#[test]
fn settings_that_make_no_sense_are_refused() {
    for (id, _, layout, commands) in layouts() {
        for broken in ["{", "[]", "null", "\"text\"", "{\"a\": }", "{} {}", "nope"] {
            assert!(layout.install(broken, &commands).is_err(), "{id} {broken}");
        }
    }
    let (layout, commands) = claude();
    for odd in [
        r#"{"hooks": []}"#,
        r#"{"hooks": "none"}"#,
        r#"{"hooks": null}"#,
        r#"{"hooks": {"PostToolUse": {}}}"#,
        r#"{"hooks": {"PostToolUse": "all"}}"#,
    ] {
        let error = layout.install(odd, &commands).unwrap_err();
        assert!(error.contains("Fix it"), "{odd}: {error}");
        // Taking out nothing works all the same.
        assert_eq!(layout.uninstall(odd).unwrap(), odd);
    }
}

#[test]
fn a_change_that_would_lose_something_is_refused() {
    let (layout, _) = claude();
    let before = r#"{"theme": "dark", "hooks": {"Stop": [{"hooks": [{"command": "a"}]}]}}"#;
    assert!(layout.prove(before, before).is_ok());
    for after in [
        "",
        "{}",
        r#"{"theme": "dark"}"#,
        r#"{"theme": "light", "hooks": {"Stop": [{"hooks": [{"command": "a"}]}]}}"#,
        r#"{"theme": "dark", "hooks": {"Stop": [{"hooks": [{"command": "b"}]}]}}"#,
    ] {
        assert!(layout.prove(before, after).is_err(), "{after}");
    }
}

#[test]
fn options_come_back_out_of_a_command() {
    let command = "/opt/bin/lyot hook claude --min-tokens 3000 --cache-hours=2";
    assert_eq!(option(command, "--min-tokens").as_deref(), Some("3000"));
    assert_eq!(option(command, "--cache-hours").as_deref(), Some("2"));
    assert_eq!(option(command, "--workspace"), None);
    assert_eq!(option("other --min-tokens 3000", "--min-tokens"), None);
}
