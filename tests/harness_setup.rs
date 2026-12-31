//! `lyot init`, `lyot hook install` and `lyot doctor --hook` on real files in a home of their own.
#![allow(clippy::unwrap_used)]
mod lab;
use lab::{LYOT, Lab, err, records, send, text};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path};

const AUTOMATIC: [&str; 11] = [
    "claude",
    "opencode",
    "copilot",
    "codex",
    "cursor",
    "antigravity",
    "grok",
    "gemini",
    "devin",
    "amp",
    "cline",
];

/// A path as it is written in JSON, where Windows needs two backslashes for one.
fn in_json(path: &str) -> String {
    path.replace('\\', "\\\\")
}

/// Every file below a folder with its text, and every link with its target.
fn tree(root: &Path) -> BTreeMap<String, String> {
    let mut all = BTreeMap::new();
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            let name = path.strip_prefix(root).unwrap().display().to_string();
            let kind = entry.file_type().unwrap();
            if kind.is_symlink() {
                let to = fs::read_link(&path).unwrap();
                all.insert(name, format!("-> {}", to.display()));
            } else if kind.is_dir() {
                folders.push(path);
            } else {
                let text = fs::read_to_string(&path).unwrap();
                // The skill is long, and only matters as a whole.
                let skill = name.ends_with("SKILL.md");
                all.insert(name, if skill { "skill: lyot".into() } else { text });
            }
        }
    }
    all
}

/// Settings as people have them: an odd order, notes, and hooks of others with Lyot's name in them.
const MESSY: &str = r#"{
  // work laptop
  "zeta": 1,
  "permissions": {"allow": ["Bash(ls:*)"],},
  "hooks": {
    "PostToolUse": [
      {
        "matcher": "Bash|PowerShell|mcp__.*",
        "hooks": [
          { "type": "command", "command": "rtk hook claude" },
          { "type": "command", "command": "~/bin/lyot-audit --all", "timeout": 3 }
        ]
      }
    ],
    "Stop": [{"hooks": [{"type": "command", "command": "say 'lyot hook claude'"}]}]
  },
  "alpha": "last"
}
"#;

#[test]
fn install_and_uninstall_give_back_the_very_same_bytes() {
    let compact = r#"{"theme":"dark","hooks":{"PostToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"keep"}]}]}}"#;
    for before in [MESSY, &MESSY.replace('\n', "\r\n"), compact, "{}", "{ }\n"] {
        for verbs in [
            ["hook install", "hook uninstall"],
            [
                "init --agent claude --global",
                "init --remove --agent claude",
            ],
        ] {
            let lab = Lab::new();
            let file = lab.write(".claude/settings.json", before);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
            }
            let was = tree(&lab.home);
            let run = |line: &str| lab.ok(&line.split(' ').collect::<Vec<_>>());
            run(verbs[0]);
            let there = fs::read_to_string(&file).unwrap();
            assert!(there.contains("hook claude\""), "{there}");
            assert_eq!(lab.read(".claude/settings.json.lyot.bak"), before);
            // Once more, and with other options, before it goes.
            run(verbs[0]);
            assert_eq!(fs::read_to_string(&file).unwrap(), there);
            lab.ok(&["hook", "install", "--min-tokens", "3000"]);
            assert!(lab.read(".claude/settings.json").contains("3000"));
            assert_eq!(lab.read(".claude/settings.json.lyot.bak"), before);
            run(verbs[1]);
            assert_eq!(tree(&lab.home), was, "{verbs:?} on {before}");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = fs::metadata(&file).unwrap().permissions().mode();
                assert_eq!(mode & 0o777, 0o600);
            }
        }
    }
}

#[test]
fn a_change_that_somebody_makes_in_between_survives() {
    let lab = Lab::new();
    lab.write(".claude/settings.json", MESSY);
    lab.ok(&["hook", "install"]);
    let there = lab.read(".claude/settings.json");
    lab.write(
        ".claude/settings.json",
        &there.replace("\"alpha\": \"last\"", "\"alpha\": \"new\""),
    );
    lab.ok(&["hook", "uninstall"]);
    assert_eq!(
        lab.read(".claude/settings.json"),
        MESSY.replace("\"alpha\": \"last\"", "\"alpha\": \"new\"")
    );
}

/// The settings of an agent with a hook of somebody else, in the group that Lyot would use too.
fn theirs(agent: &str) -> Option<(&'static str, &'static str)> {
    Some(match agent {
        "claude" => (".claude/settings.json", MESSY),
        "codex" => (
            ".codex/hooks.json",
            r#"{"hooks": {"PreToolUse": [{"matcher": "^Bash$", "hooks": [{"type": "command", "command": "guard lyot"}]}]}}"#,
        ),
        "cursor" => (
            ".cursor/hooks.json",
            "{\n  \"version\": 1,\n  \"hooks\": {\n    \"preToolUse\": [{\"command\": \"./guard.sh\", \"matcher\": \"Shell\"}]\n  }\n}\n",
        ),
        "antigravity" => (
            ".gemini/config/hooks.json",
            r#"{"guard": {"PostToolUse": [{"matcher": "run_command", "hooks": [{"command": "a"}]}]}}"#,
        ),
        "gemini" => (
            ".gemini/settings.json",
            "{\n    \"ui\": {\"theme\": \"x\"},\n    \"hooks\": {\"BeforeTool\": [{\"matcher\": \"*\", \"hooks\": [{\"type\": \"command\", \"command\": \"a\"}]}]}\n}",
        ),
        "devin" => (
            if cfg!(windows) {
                "AppData/Roaming/devin/config.json"
            } else {
                ".config/devin/config.json"
            },
            r#"{"theme":"x","hooks":{"PreToolUse":[{"matcher":"exec","hooks":[{"type":"command","command":"a"}]}]}}"#,
        ),
        _ => return None,
    })
}

#[test]
fn every_agent_can_be_set_up_and_left_without_a_trace() {
    std::thread::scope(|all| {
        for agent in AUTOMATIC {
            all.spawn(move || {
                let lab = Lab::new();
                if let Some((file, text)) = theirs(agent) {
                    lab.write(file, text);
                }
                let was = tree(&lab.home);
                let set = lab.json(&["init", "--global", "--agent", agent]);
                let row = &set["agents"][0];
                assert_eq!(set["ok"], true, "{set}");
                assert_eq!(
                    (&row["agent"], &row["action"], &row["state"]),
                    (&json!(agent), &json!("installed"), &json!("installed"))
                );
                assert_eq!(row["skill"]["state"], "installed", "{set}");
                let kept = row["preserved_hooks"].as_u64().unwrap();
                assert_eq!(kept > 0, theirs(agent).is_some(), "{set}");
                let there = tree(&lab.home);
                assert_eq!(
                    lab.json(&["init", "--agent", agent])["agents"][0]["action"],
                    "kept"
                );
                assert_eq!(tree(&lab.home), there, "{agent}: a second time");

                // The older commands do the same.
                let status = lab.json(&["hook", "status", "--agent", agent]);
                assert_eq!(status["state"], "installed", "{status}");
                let hooks = lab.json(&["hook", "uninstall", "--agent", agent]);
                assert_eq!(hooks["action"], "removed", "{hooks}");
                let hooks = lab.json(&["hook", "install", "--agent", agent]);
                assert_eq!(hooks["action"], "installed", "{hooks}");
                assert_eq!(tree(&lab.home), there, "{agent}: hook install");

                let gone = lab.json(&["init", "--remove", "--agent", agent]);
                assert_eq!(gone["agents"][0]["action"], "removed", "{gone}");
                assert_eq!(tree(&lab.home), was, "{agent}");
            });
        }
    });
}

#[test]
fn every_agent_can_be_set_up_for_a_project() {
    std::thread::scope(|all| {
        for agent in AUTOMATIC {
            all.spawn(move || {
                let lab = Lab::new();
                let set = lab.json(&["init", "--project", "--agent", agent]);
                assert_eq!(set["scope"], "project");
                assert_eq!(set["agents"][0]["state"], "installed", "{set}");
                assert!(
                    tree(&lab.home).is_empty(),
                    "{agent} wrote to the home folder"
                );
                // Other people have Lyot elsewhere, so the file only has its name.
                let files = tree(&lab.work);
                for (name, text) in &files {
                    assert!(!text.contains(&in_json(LYOT)), "{agent} {name}: {text}");
                }
                assert!(
                    files.values().any(|text| text.contains("lyot")),
                    "{files:?}"
                );
                lab.json(&["init", "--project", "--remove", "--agent", agent]);
                assert!(tree(&lab.work).is_empty(), "{agent}: {:?}", tree(&lab.work));
            });
        }
    });
}

#[test]
fn one_table_feeds_every_command() {
    let lab = Lab::new();
    let coverage = lab.json(&["hook", "coverage"]);
    let init = lab.json(&["init", "--status"]);
    let hook = lab.json(&["hook", "status"]);
    let table = coverage["harnesses"].as_array().unwrap();
    assert_eq!(table.len(), 15);
    for (at, one) in table.iter().enumerate() {
        for row in [&init["agents"][at], &hook["harnesses"][at]] {
            for key in ["agent", "name", "automatic", "mode", "limits"] {
                assert_eq!(row[key], one[key], "{key} of {}", one["agent"]);
            }
        }
    }
    let automatic: Vec<&str> = table
        .iter()
        .filter(|one| one["automatic"] == true)
        .map(|one| one["agent"].as_str().unwrap())
        .collect();
    assert_eq!(automatic, AUTOMATIC);
}

#[test]
fn guidance_is_never_called_automatic() {
    let lab = Lab::new();
    for agent in ["goose", "aider", "cline-ide", "windsurf"] {
        let set = lab.json(&["init", "--agent", agent]);
        let row = &set["agents"][0];
        assert_eq!(row["automatic"], false, "{set}");
        assert_eq!(row["mode"], "guidance only (non-automatic)");
        assert_eq!(row["commands"], json!([]));
        assert_eq!(row["state"], "installed", "{set}");
        let shown = lab.ok(&["init", "--status", "--agent", agent]);
        assert!(shown.contains("guidance only (non-automatic)"), "{shown}");
        // There is no hook to set up, and saying otherwise would be a lie.
        let out = send(&mut lab.lyot(&["hook", "install", "--agent", agent]), "");
        assert!(!out.status.success(), "{agent}");
    }
    let hooks = lab.json(&["doctor", "--hook"]);
    assert_eq!(hooks["checks"], json!([]));
}

#[test]
fn a_dry_run_tells_what_is_there_from_what_would_be() {
    let lab = Lab::new();
    lab.write(".claude/settings.json", MESSY);
    lab.write(".codex/config.toml", "");
    let was = tree(&lab.home);
    let dry = lab.json(&["hook", "install", "--dry-run"]);
    assert_eq!(dry["dry_run"], true);
    assert_eq!(dry["action"], "would_install");
    // Lyot 0.2 said "installed" here.
    assert_eq!(dry["state"], "absent", "{dry}");
    assert!(dry["command"].is_null(), "{dry}");
    assert_eq!(dry["planned"]["state"], "installed");
    let planned = dry["planned"]["command"].as_str().unwrap();
    assert!(
        planned.replace(".exe", "").ends_with("lyot hook claude"),
        "{planned}"
    );
    assert_eq!(dry["preserved_hooks"], 3);
    let dry = lab.json(&["init", "--all", "--dry-run"]);
    for row in dry["agents"].as_array().unwrap() {
        assert_eq!(row["state"], "absent", "{row}");
        assert_eq!(row["action"], "would_install", "{row}");
        assert_eq!(row["planned"]["state"], "installed", "{row}");
        assert_eq!(row["commands"], json!([]), "{row}");
    }
    assert_eq!(tree(&lab.home), was, "a dry run wrote something");

    lab.ok(&["hook", "install"]);
    let there = tree(&lab.home);
    let dry = lab.json(&["hook", "install", "--dry-run", "--min-tokens", "3000"]);
    assert_eq!(dry["action"], "would_update");
    assert_eq!(dry["state"], "installed");
    assert_eq!(dry["min_tokens"], 2500);
    assert_eq!(dry["planned"]["min_tokens"], 3000);
    let dry = lab.json(&["hook", "uninstall", "--dry-run"]);
    assert_eq!(
        (&dry["state"], &dry["planned"]["state"]),
        (&json!("installed"), &json!("absent"))
    );
    let dry = lab.json(&["init", "--remove", "--dry-run"]);
    assert_eq!(dry["agents"][0]["action"], "would_remove");
    assert_eq!(dry["agents"][0]["state"], "installed");
    assert_eq!(tree(&lab.home), there);
}

#[test]
fn all_means_every_agent_that_is_here() {
    let lab = Lab::new();
    assert!(lab.ok(&["init", "--all"]).contains("No coding agent"));
    assert!(tree(&lab.home).is_empty());
    lab.write(".claude/settings.json", MESSY);
    lab.write(".codex/config.toml", "");
    let set = lab.json(&["init", "--all"]);
    let names: Vec<&str> = set["agents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["agent"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["claude", "codex"]);
    let shown = lab.ok(&["init"]);
    assert!(
        shown.contains("Nothing changed."),
        "without a terminal nobody can answer: {shown}"
    );
    lab.ok(&["init", "--remove", "--agent", "all"]);
    assert_eq!(lab.read(".claude/settings.json"), MESSY);
    assert_eq!(tree(&lab.home).len(), 2, "{:?}", tree(&lab.home).keys());
}

#[test]
fn yes_does_not_reach_past_the_agents_you_name() {
    let lab = Lab::new();
    lab.write(".claude/settings.json", MESSY);
    lab.write(".codex/config.toml", "");
    lab.write(".cursor/mcp.json", "{}");
    let agents = |args: &[&str]| -> Vec<String> {
        let set = lab.json(args);
        let rows = set["agents"].as_array().unwrap().iter();
        rows.map(|a| a["agent"].as_str().unwrap().to_owned())
            .collect()
    };
    for yes in ["--yes", "-y", "--all"] {
        let was = tree(&lab.home);
        assert_eq!(
            agents(&["init", "--agent", "codex", yes, "--dry-run"]),
            ["codex"]
        );
        assert_eq!(tree(&lab.home), was);
        assert_eq!(agents(&["init", "--agent", "codex", yes]), ["codex"]);
        assert_eq!(lab.read(".claude/settings.json"), MESSY, "{yes}");
        assert!(!lab.home.join(".cursor/hooks.json").exists(), "{yes}");

        lab.ok(&["init", yes]);
        let claude = lab.read(".claude/settings.json");
        assert_ne!(claude, MESSY, "{yes}");
        assert_eq!(
            agents(&["init", "--remove", "--agent", "codex", yes]),
            ["codex"]
        );
        assert_eq!(lab.read(".claude/settings.json"), claude, "{yes}");
        assert!(lab.home.join(".cursor/hooks.json").exists(), "{yes}");
        lab.ok(&["init", "--remove", yes]);
        assert_eq!(lab.read(".claude/settings.json"), MESSY, "{yes}");
    }
    assert_eq!(
        agents(&["init", "--agent", "codex,all", "--dry-run"]),
        ["claude", "codex", "cursor"]
    );
}

#[test]
fn one_broken_file_does_not_stop_the_others() {
    let lab = Lab::new();
    for broken in ["{\"hooks\": ", "[]", "{\"hooks\": {\"PostToolUse\": 3}}"] {
        lab.write(".claude/settings.json", broken);
        lab.write(".codex/config.toml", "");
        let out = send(&mut lab.lyot(&["--json", "init", "--all"]), "");
        assert_eq!(out.status.code(), Some(1));
        let set: Value = serde_json::from_str(&text(&out)).unwrap();
        assert_eq!(set["ok"], false);
        let error = set["agents"][0]["error"].as_str().unwrap();
        assert!(
            error.contains("settings.json") && error.contains("Fix it"),
            "{error}"
        );
        assert_eq!(set["agents"][1]["state"], "installed", "{set}");
        assert_eq!(lab.read(".claude/settings.json"), broken);
        assert!(!lab.home.join(".claude/settings.json.lyot.bak").exists());
        lab.ok(&["init", "--remove", "--agent", "codex"]);
    }
}

#[test]
fn a_claude_profile_has_settings_of_its_own() {
    let lab = Lab::new();
    lab.write(".claude/settings.json", "{}\n");
    lab.write(".claude-work/settings.json", MESSY);
    lab.write(".claude-extra/projects/p/x.jsonl", "");
    let work = lab.home.join(".claude-work");
    let mut set = lab.lyot(&["--json", "hook", "install"]);
    let out = send(set.env("CLAUDE_CONFIG_DIR", &work), "");
    let set: Value = serde_json::from_str(&text(&out)).unwrap();
    assert_eq!(set["path"], json!(work.join("settings.json")));
    assert_eq!(lab.read(".claude/settings.json"), "{}\n");
    assert!(
        lab.read(".claude-work/settings.json")
            .contains(&in_json(LYOT))
    );

    // Without the variable, the status still says that there are others.
    let status = lab.json(&["hook", "status"]);
    assert_eq!(status["state"], "absent");
    let others: Vec<(&str, &str)> = status["other_profiles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            let path = Path::new(p["path"].as_str().unwrap()).parent().unwrap();
            (
                path.file_name().unwrap().to_str().unwrap(),
                p["state"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        others,
        [(".claude-extra", "absent"), (".claude-work", "installed")]
    );

    // One command for all of them, and back.
    let all = lab.json(&["init", "--agent", "claude", "--all-profiles"]);
    assert_eq!(all["agents"].as_array().unwrap().len(), 3, "{all}");
    for name in [".claude", ".claude-work", ".claude-extra"] {
        let text = lab.read(&format!("{name}/settings.json"));
        assert!(text.contains(&in_json(LYOT)), "{name}: {text}");
    }
    lab.ok(&["init", "--remove", "--agent", "claude", "--all-profiles"]);
    assert_eq!(lab.read(".claude/settings.json"), "{}\n");
    assert!(!lab.home.join(".claude-extra/settings.json").exists());
    // This one was set up before, with a copy of what it was then.
    assert_eq!(lab.read(".claude-work/settings.json"), MESSY);
}

#[cfg(unix)]
#[test]
fn links_at_home_stay_and_links_in_a_project_are_refused() {
    use std::os::unix::fs::symlink;
    // Settings that live in a repository for dotfiles, as a folder and as a file.
    let lab = Lab::new();
    let file = lab.write("dotfiles/claude/settings.json", MESSY);
    symlink("dotfiles/claude", lab.home.join(".claude")).unwrap();
    lab.write("dotfiles/codex.json", "{}\n");
    fs::create_dir(lab.home.join(".codex")).unwrap();
    symlink("../dotfiles/codex.json", lab.home.join(".codex/hooks.json")).unwrap();
    let was = tree(&lab.home);
    lab.ok(&["init", "--agent", "claude,codex"]);
    assert!(fs::read_to_string(&file).unwrap().contains(&in_json(LYOT)));
    assert!(lab.read("dotfiles/codex.json").contains(&in_json(LYOT)));
    let there = tree(&lab.home);
    assert_eq!(there[".claude"], "-> dotfiles/claude");
    assert_eq!(there[".codex/hooks.json"], "-> ../dotfiles/codex.json");
    lab.ok(&["init", "--remove", "--agent", "claude,codex"]);
    assert_eq!(tree(&lab.home), was);

    // A project can come from anybody.
    let lab = Lab::new();
    let outside = lab.write("outside/settings.json", "{}\n");
    symlink(lab.home.join("outside"), lab.work.join(".claude")).unwrap();
    let out = send(&mut lab.lyot(&["hook", "install", "--project"]), "");
    assert!(!out.status.success());
    assert!(err(&out).contains("symlink"), "{}", err(&out));
    assert_eq!(fs::read_to_string(outside).unwrap(), "{}\n");
}

#[cfg(unix)]
#[test]
fn a_file_that_nobody_should_write_stays() {
    use std::os::unix::fs::PermissionsExt;
    let lab = Lab::new();
    let file = lab.write(".claude/settings.json", MESSY);
    fs::set_permissions(&file, fs::Permissions::from_mode(0o444)).unwrap();
    let out = send(&mut lab.lyot(&["hook", "install"]), "");
    assert!(!out.status.success());
    assert!(err(&out).contains("read-only"), "{}", err(&out));
    assert_eq!(fs::read_to_string(&file).unwrap(), MESSY);
}

#[test]
fn a_plugin_that_somebody_edited_stays() {
    let lab = Lab::new();
    lab.ok(&["init", "--agent", "opencode"]);
    let name = ".config/opencode/plugins/lyot.js";
    let edited = lab.read(name) + "// mine\n";
    lab.write(name, &edited);
    let status = lab.json(&["init", "--status", "--agent", "opencode"]);
    assert_eq!(status["agents"][0]["state"], "edited");
    for args in [
        ["init", "--agent", "opencode"].as_slice(),
        &["init", "--remove", "--agent", "opencode"],
    ] {
        let out = send(&mut lab.lyot(args), "");
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert!(text(&out).contains("edited"), "{}", text(&out));
        assert_eq!(lab.read(name), edited);
    }
    // One that was never Lyot's.
    let lab = Lab::new();
    lab.write(name, "export default {}\n");
    let out = send(&mut lab.lyot(&["init", "--agent", "opencode"]), "");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(lab.read(name), "export default {}\n");
}

#[test]
fn a_skill_that_others_read_stays_with_them() {
    let lab = Lab::new();
    lab.write(".codex/config.toml", "");
    lab.write(".cursor/x", "");
    lab.ok(&["init", "--agent", "codex,cursor"]);
    lab.ok(&["init", "--remove", "--agent", "cursor"]);
    assert!(
        lab.read(".agents/skills/lyot/SKILL.md")
            .contains("name: lyot")
    );
    lab.ok(&["init", "--remove", "--agent", "codex"]);
    assert!(!lab.home.join(".agents/skills/lyot/SKILL.md").exists());
}

#[test]
fn the_self_test_starts_every_hook_that_is_set_up() {
    let lab = Lab::new();
    let agents = AUTOMATIC.join(",");
    lab.ok(&["init", "--agent", &agents]);
    let was = tree(&lab.home);
    let report = lab.json(&["doctor", "--hook"]);
    assert_eq!(report["ok"], true, "{report}");
    // It must not look like more than it is.
    assert_eq!(report["live_session_observed"], false);
    let checks = report["checks"].as_array().unwrap();
    for agent in AUTOMATIC {
        assert!(checks.iter().any(|c| c["agent"] == agent), "{agent}");
    }
    for check in checks {
        assert!(check["latency_ms"].is_u64(), "{check}");
    }
    assert_eq!(tree(&lab.home), was, "a test left something behind");
    assert!(!lab.state.exists(), "a test counts in nobody's savings");
}

#[cfg(unix)]
#[test]
fn the_self_test_finds_hooks_that_do_not_work() {
    let lab = Lab::new();
    lab.ok(&["hook", "install", "--bin", "/nowhere/lyot"]);
    let out = send(&mut lab.lyot(&["--json", "doctor", "--hook"]), "");
    assert_eq!(out.status.code(), Some(1));
    let report: Value = serde_json::from_str(&text(&out)).unwrap();
    assert_eq!(report["checks"][0]["ok"], false, "{report}");
    let warnings = report["warnings"].to_string();
    assert!(warnings.contains("does not exist"), "{warnings}");

    // A program with the right name that says something else.
    let other = lab.program("lyot", "cat >/dev/null; echo hello");
    lab.ok(&["hook", "install", "--bin", other.to_str().unwrap()]);
    let out = send(&mut lab.lyot(&["doctor", "--hook"]), "");
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out).contains("FAIL"), "{}", text(&out));

    lab.write(
        ".claude/settings.json",
        &format!(
            r#"{{"disableAllHooks": true, "hooks": {{"PostToolUse": [{{"matcher": "*", "hooks": [{{"type": "command", "command": "{LYOT} hook claude"}}]}}]}}}}"#
        ),
    );
    let report = lab.json(&["doctor", "--hook"]);
    let warnings = report["warnings"].to_string();
    assert!(warnings.contains("disableAllHooks"), "{warnings}");
}

/// `init` and `wrap` were free names for a filter until this release.
#[test]
fn a_saved_filter_with_a_new_name_of_lyots_still_works() {
    for name in ["init", "wrap"] {
        let lab = Lab::new();
        let data = r#"[{"id":1,"body":"long"},{"id":2,"body":"long"}]"#;
        // Without a saved filter the name means the command, even with data on stdin.
        let out = send(&mut lab.lyot(&[name]), data);
        assert!(!text(&out).contains("\"id\""), "{}", text(&out));
        // Nobody can save one now.
        let out = send(&mut lab.lyot(&["--save", name, "--keep", "id"]), data);
        assert!(err(&out).contains("is a Lyot command"), "{}", err(&out));
        // This is one from before.
        let out = send(
            &mut lab.lyot(&["--save", "older", "--exclude", "body"]),
            data,
        );
        assert!(out.status.success(), "{}", err(&out));
        let filtered = text(&out);
        assert!(!filtered.contains("long"), "{filtered}");
        let db = rusqlite::Connection::open(lab.state.join("default.sqlite3")).unwrap();
        db.execute_batch(&format!(
            "PRAGMA foreign_keys=OFF; UPDATE revisions SET source = '{name}'; UPDATE revision_notes SET source = '{name}';"
        ))
        .unwrap();
        drop(db);

        let out = send(&mut lab.lyot(&[name]), data);
        assert!(out.status.success(), "{}", err(&out));
        assert_eq!(text(&out), filtered);
        assert!(err(&out).contains("lyot profile apply"), "{}", err(&out));
        let out = send(&mut lab.lyot(&["profile", "apply", name]), data);
        assert_eq!(text(&out), filtered, "{}", err(&out));
        assert!(!err(&out).contains("Note:"), "{}", err(&out));
        // With an option or without data it is the new command all the same.
        let status = send(&mut lab.lyot(&["init", "--status"]), data);
        assert!(!text(&status).contains("\"id\""), "{}", text(&status));
    }
}

#[test]
fn what_init_prints_fits_a_terminal() {
    let lab = Lab::new();
    lab.write(".claude/settings.json", MESSY);
    let shown = lab.ok(&["init", "--status"]);
    for word in [
        "AGENT",
        "MODE",
        "STATE",
        "OTHER HOOKS",
        "Replace-After",
        "3 kept",
    ] {
        assert!(shown.contains(word), "no {word} in\n{shown}");
    }
    assert!(!shown.contains(records(1).as_str()));
}

/// The docs show the table that the program has.
#[test]
fn the_docs_list_the_same_agents() {
    let docs = include_str!("../docs/agent.md");
    let rows: Vec<Vec<&str>> = docs
        .lines()
        .skip_while(|line| !line.starts_with("| Agent |"))
        .skip(2)
        .take_while(|line| line.starts_with('|'))
        .map(|line| line.trim_matches('|').split('|').map(str::trim).collect())
        .collect();
    let coverage = Lab::new().json(&["hook", "coverage"]);
    let table: Vec<Vec<String>> = coverage["harnesses"]
        .as_array()
        .unwrap()
        .iter()
        .map(|one| {
            let part = |key: &str| one[key].as_str().unwrap().to_owned();
            vec![part("name"), part("mode"), format!("`{}`", part("agent"))]
        })
        .collect();
    assert_eq!(rows, table);
}
