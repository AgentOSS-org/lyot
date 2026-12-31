//! Agents that no hook can help. They get the skill, or a file with rules, and Lyot says plainly
//! that nothing happens by itself.
use super::{
    Harness, Setup, Way,
    env::Env,
    event::{Call, NOT_OURS},
    guard::Pass,
};
use serde_json::Value;
use std::{fs, path::PathBuf};

const fn guidance(id: &'static str, name: &'static str) -> Harness {
    Harness {
        id,
        name,
        shell: Way::Guidance,
        mcp: Way::Guidance,
        setup: Setup::Guidance,
        traces: |_| Vec::new(),
        programs: &[],
        file: |_, _| PathBuf::new(),
        skill: super::shared_skill,
        answer,
        rules: None,
        evidence: "vendor docs",
        limits: "nothing is automatic. The agent has to choose to use Lyot",
        next: "Start a new session.",
    }
}

fn answer(_: &Call<'_>) -> Result<Value, Pass> {
    Err(NOT_OURS)
}

pub static GOOSE: Harness = Harness {
    traces: |env| vec![env.config().join("goose")],
    programs: &["goose"],
    ..guidance("goose", "Goose")
};

pub static AIDER: Harness = Harness {
    traces: |env| vec![env.home.join(".aider.conf.yml"), env.home.join(".aider")],
    programs: &["aider"],
    skill: |env, project| {
        if project {
            env.cwd.join(".aider.lyot.md")
        } else {
            env.home.join(".aider/lyot.md")
        }
    },
    next: "Aider only reads it if you name it: aider --read FILE, or a read: line in .aider.conf.yml.",
    ..guidance("aider", "Aider")
};

pub static CLINE_IDE: Harness = Harness {
    traces: |env| {
        let mut all = vec![
            env.home.join("Documents/Cline"),
            env.home.join("Cline/Rules"),
        ];
        for editor in [".vscode", ".vscode-server", ".cursor", ".windsurf"] {
            all.extend(extension(env, editor, "saoudrizwan.claude-dev-"));
        }
        all
    },
    skill: |env, project| {
        if project {
            env.cwd.join(".clinerules/lyot.md")
        } else {
            env.home.join("Documents/Cline/Rules/lyot.md")
        }
    },
    ..guidance("cline-ide", "Cline in VS Code and JetBrains")
};

pub static WINDSURF: Harness = Harness {
    traces: |env| vec![env.home.join(".codeium/windsurf")],
    programs: &["windsurf"],
    skill: |env, project| {
        if project {
            env.cwd.join(".windsurf")
        } else {
            env.home.join(".codeium/windsurf")
        }
        .join("skills/lyot/SKILL.md")
    },
    ..guidance("windsurf", "Windsurf Cascade (legacy)")
};

fn extension(env: &Env, editor: &str, name: &str) -> Option<PathBuf> {
    let list = fs::read_dir(env.home.join(editor).join("extensions")).ok()?;
    let mut paths = list
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(name));
    paths.next().map(|e| e.path())
}
