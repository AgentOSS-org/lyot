//! Agents that load a plugin in place of a command. Lyot owns that whole file, so nothing has to be
//! merged. Its first line tells whether somebody edited the rest.
use super::{
    Harness, Options, Phase, Setup, Way,
    event::{Call, NOT_OURS},
    file::digest,
    guard::{Pass, Seen, USUAL_CUT, source},
};
use serde_json::{Value, json};

const FIRST: &str =
    "// Managed by Lyot. Changes get lost. Remove with: lyot init --remove --agent ";

/// What the first line of such a file says.
#[derive(Debug)]
pub struct Found {
    pub version: String,
    pub edited: bool,
    /// The command that the plugin runs, as it would be in a hook.
    pub command: String,
}

/// The plugin, ready to write.
pub fn write(id: &str, version: &str, code: &str, options: &Options) -> String {
    let bin = Value::from(options.bin.to_string_lossy()).to_string();
    let flags = Value::from(options.flags()).to_string();
    // A Windows checkout can change the line ends of the code.
    let code = code
        .replace("\r\n", "\n")
        .replace("__BIN__", &bin)
        .replace("__FLAGS__", &flags)
        .replace("__ID__", id);
    format!("{FIRST}{id}\n// {id} {version} {}\n{code}", digest(&code))
}

pub fn read(id: &str, text: &str) -> Option<Found> {
    let text = text.replace("\r\n", "\n");
    let rest = text
        .strip_prefix(FIRST)?
        .strip_prefix(id)?
        .strip_prefix('\n')?;
    let (line, code) = rest.split_once('\n')?;
    let mut words = line.strip_prefix("// ")?.split(' ');
    let (_, version, sum) = (
        words.next().filter(|w| *w == id)?,
        words.next()?,
        words.next()?,
    );
    let value = |name: &str| -> Option<Value> {
        let line = code.lines().find_map(|line| line.strip_prefix(name))?;
        serde_json::from_str(line).ok()
    };
    let bin = value("const BIN = ")
        .and_then(|v| v.as_str().map(super::quoted_text))
        .unwrap_or_default();
    let flags: Vec<String> = value("const FLAGS = ")
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let mut command = format!("{bin} hook run {id} post");
    for flag in flags {
        command.push(' ');
        command.push_str(&flag);
    }
    Some(Found {
        version: version.to_owned(),
        edited: digest(code) != sum,
        command,
    })
}

pub static AMP: Harness = Harness {
    id: "amp",
    name: "Amp",
    shell: Way::ReplaceAfter,
    mcp: Way::ReplaceAfter,
    setup: Setup::Plugin {
        version: "1",
        code: concat!(
            include_str!("../../assets/plugins/ask.js"),
            include_str!("../../assets/plugins/amp.ts")
        ),
    },
    traces: |env| vec![env.config().join("amp")],
    programs: &["amp"],
    file: |env, project| {
        if project {
            env.cwd.join(".amp")
        } else {
            env.config().join("amp")
        }
        .join("plugins/lyot.ts")
    },
    skill: super::shared_skill,
    answer,
    rules: None,
    evidence: "vendor docs, tested with sample events and a stub host",
    limits: "tools that run on Amp's servers have no hook",
    next: "Restart Amp.",
};

pub static CLINE: Harness = Harness {
    id: "cline",
    name: "Cline CLI",
    shell: Way::ReplaceAfter,
    mcp: Way::ReplaceAfter,
    setup: Setup::Plugin {
        version: "1",
        code: concat!(
            include_str!("../../assets/plugins/ask.js"),
            include_str!("../../assets/plugins/cline.ts")
        ),
    },
    traces: |env| vec![env.home.join(".cline")],
    programs: &["cline"],
    file: |env, project| if project { &env.cwd } else { &env.home }.join(".cline/plugins/lyot.ts"),
    skill: |env, project| {
        if project { &env.cwd } else { &env.home }.join(".cline/skills/lyot/SKILL.md")
    },
    answer,
    rules: None,
    evidence: "vendor docs, tested with sample events and a stub host",
    limits: "VS Code and JetBrains do not load plugins",
    next: "Restart Cline.",
};

/// Amp and Cline hand over a result of any shape, and get the same shape back.
fn answer(call: &Call<'_>) -> Result<Value, Pass> {
    if call.phase != Phase::Post {
        return Err(NOT_OURS);
    }
    let command = ["command", "cmd"]
        .iter()
        .find_map(|k| call.input()?.get(*k)?.as_str());
    call.foreign(command)?;
    let output = call.get(&["output"]).ok_or("It has no result.")?;
    let changed = call.guard.blocks(
        &source(call.tool(), command),
        output,
        &Seen::AtMost(USUAL_CUT),
    )?;
    Ok(json!({"output": changed}))
}
