//! Decide whether a result is worth a card, keep the original, and draw the card. Every agent and
//! `lyot wrap` go through here, so what holds for one holds for all.
use super::card::{self, Kept};
use crate::{
    engine::{self, Output},
    store::{self, KEPT_IN_HOOK, Store},
};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

pub const MIN_TOKENS: u32 = 2500;
pub const CACHE_HOURS: u32 = 1;

/// Why a result stays as it is. Shown only with LYOT_HOOK_DEBUG=1.
pub type Pass = &'static str;

/// Most agents cut a result at about this many tokens by themselves. Lyot cannot claim to have
/// saved what an agent would never have read.
pub const USUAL_CUT: usize = 10_000;

/// What the agent would have read without Lyot.
#[derive(Clone, Debug)]
pub enum Seen {
    All,
    /// All of it, but no more than so many tokens.
    AtMost(usize),
    /// This text, which holds a part of the result.
    Preview(String),
    /// This text, which holds nothing of the result and sends the agent off to read a file. A card
    /// can cost more than it and still be the shorter way.
    Notice(String),
}

/// One result, on its way to an agent.
#[derive(Debug)]
pub struct Response<'a> {
    pub source: &'a str,
    pub text: &'a str,
    pub seen: Seen,
    /// Where the agent itself has the whole result.
    pub file: Option<&'a Path>,
    /// Where the result could go if Lyot cannot use its own storage.
    pub spare: Option<fn(&str) -> Option<PathBuf>>,
}

#[derive(Clone, Debug)]
pub struct Guard {
    pub min_tokens: usize,
    pub hours: u32,
    pub workspace: String,
    /// Commands on a card run without the options of this hook, so they have to name its workspace.
    pub named: bool,
}

impl Guard {
    /// The card for this result, or why there is none. The original is safe before a card exists.
    pub fn card(&self, result: &Response<'_>) -> Result<String, Pass> {
        let text = result.text;
        if text.starts_with(card::FIRST) {
            return Err("It is a card already.");
        }
        // A token is at least a byte, so most results are done here.
        if text.len() < self.min_tokens {
            return Err("It is small.");
        }
        let keep = self.hours > 0 && text.len() <= KEPT_IN_HOOK;
        if !keep && result.file.is_none() {
            return Err("Nothing would keep the original.");
        }
        if !engine::looks_structured_for_hook(text) {
            return Err("It is no structured data.");
        }
        let costs = engine::costs_at(text, None).map_err(|_| "It is no valid structured data.")?;
        if costs.input_tokens < self.min_tokens {
            return Err("It is small.");
        }
        let count =
            |text: &str| engine::tokens(text, "o200k_base").map_err(|_| "Unable to count tokens.");
        let full = costs.input_tokens;
        let (read, note) = match &result.seen {
            Seen::All => (full, None),
            Seen::AtMost(most) => (
                full.min(*most),
                Some("agents cut a longer result themselves"),
            ),
            Seen::Preview(text) => (
                count(text)?,
                Some("the agent puts a longer result in a file and shows this much"),
            ),
            Seen::Notice(text) => (
                count(text)?,
                Some("the agent had put the result in a file and shown a notice"),
            ),
        };
        let done = |text: String| -> Result<Output, Pass> {
            let output_tokens = count(&text)?;
            if output_tokens >= read && !matches!(result.seen, Seen::Notice(_)) {
                return Err("A card would not be shorter.");
            }
            Ok(Output {
                text,
                format: "hook".into(),
                input_format: costs.input_format.unwrap_or("JSON"),
                input_tokens: read,
                output_tokens,
                fields: costs.fields.iter().map(|f| f.name.clone()).collect(),
                omitted: Vec::new(),
                notes: note
                    .filter(|_| read < full)
                    .map(|why| {
                        format!("Savings count from {read} tokens, not from all {full}: {why}.")
                    })
                    .into_iter()
                    .collect(),
                warnings: Vec::new(),
            })
        };
        let db = Store::open_in_hook(&self.workspace);
        if keep && let (Ok(db), Ok(id)) = (&db, store::run_id()) {
            let workspace = self.named.then_some(self.workspace.as_str());
            let out = done(card::draw(
                &costs,
                text,
                Kept::Run(&id, self.hours, workspace),
            ))?;
            if db
                .record_as(id, result.source, text, &out, self.hours)
                .is_ok_and(|entry| entry.cached)
            {
                return Ok(out.text);
            }
        }
        let spare = match (result.file, result.spare) {
            (None, Some(keep)) => keep(text),
            _ => None,
        };
        let path = result.file.or(spare.as_deref());
        let path = path.ok_or("Unable to keep the original.")?;
        let out = done(card::draw(&costs, text, Kept::File(path))).inspect_err(|_| {
            if let Some(path) = &spare {
                let _ = std::fs::remove_file(path);
            }
        })?;
        if let Ok(db) = db
            && let Ok(id) = store::run_id()
        {
            // The totals still count it.
            let _ = db.record_as(id, result.source, text, &out, 0);
        }
        Ok(out.text)
    }

    /// The same for a text that has some lines of the agent above the result.
    pub fn framed(&self, source: &str, text: &str, seen: Seen) -> Result<String, Pass> {
        let (lead, body) = lead(text)?;
        let card = self.card(&Response {
            source,
            text: body,
            seen,
            file: None,
            spare: None,
        })?;
        Ok(format!("{lead}{card}"))
    }

    /// The result of an MCP tool: a text, a list of blocks, or an object that holds such a list.
    /// Only text changes. Images and the like stay where they are.
    pub fn blocks(&self, source: &str, response: &Value, seen: &Seen) -> Result<Value, Pass> {
        match response {
            Value::String(text) => self.framed(source, text, seen.clone()).map(Value::from),
            Value::Array(all) => {
                let mut why = "It holds no text.";
                let mut changed = false;
                let all = all
                    .iter()
                    .map(|block| {
                        let text = block.get("text").and_then(Value::as_str);
                        let text = text
                            .filter(|_| block.get("type").and_then(Value::as_str) == Some("text"));
                        let mut block = block.clone();
                        match text.map(|text| self.framed(source, text, seen.clone())) {
                            Some(Ok(card)) => {
                                changed = true;
                                block["text"] = card.into();
                            }
                            Some(Err(pass)) => why = pass,
                            None => (),
                        }
                        block
                    })
                    .collect();
                if changed {
                    Ok(Value::Array(all))
                } else {
                    Err(why)
                }
            }
            Value::Object(all) => {
                if ["isError", "is_error"]
                    .iter()
                    .any(|k| all.get(*k) == Some(&Value::Bool(true)))
                {
                    return Err("The tool failed.");
                }
                if ["exitCode", "exit_code"]
                    .iter()
                    .any(|k| all.get(*k).and_then(Value::as_i64).is_some_and(|n| n != 0))
                {
                    return Err("The command failed.");
                }
                let key = ["content", "output"]
                    .into_iter()
                    .find(|k| all.contains_key(*k));
                let key = key.ok_or("It has an unknown shape.")?;
                let content = self.blocks(source, &all[key], seen)?;
                // The same data once more, for programs.
                let rest = all
                    .iter()
                    .filter(|(k, _)| {
                        !matches!(k.as_str(), "structuredContent" | "structured_content")
                    })
                    .map(|(k, v)| (k.clone(), v.clone()));
                let mut out: Map<String, Value> = rest.collect();
                out.insert(key.into(), content);
                Ok(Value::Object(out))
            }
            _ => Err("It has an unknown shape."),
        }
    }
}

/// Some agents write above a result how the command ended. Split that off, so that the data can be
/// read, and refuse if the command failed.
fn lead(text: &str) -> Result<(&str, &str), Pass> {
    const LINES: usize = 8;
    let mut at = 0;
    for line in text.split_inclusive('\n').take(LINES) {
        let start = line.trim_start().to_ascii_lowercase();
        if start.starts_with(['{', '[', '<', '-']) || line.len() > 200 {
            break;
        }
        let code = start
            .split_once("exit code")
            .or_else(|| start.split_once("exited with code"));
        if let Some((_, code)) = code {
            let code = code
                .trim_start_matches([':', ' '])
                .trim_start_matches("code")
                .trim();
            if code.trim_end_matches('.') != "0" {
                return Err("The command failed.");
            }
        }
        at += line.len();
        if matches!(start.trim_end(), "output:" | "command output:") {
            let body = text[at..].trim_start_matches(['\r', '\n']);
            return Ok(text.split_at(text.len() - body.len()));
        }
    }
    match text.strip_prefix("Output: ") {
        Some(body) => Ok(("Output: ", body)),
        None => Ok(("", text)),
    }
}

/// A label for the totals. It only ever holds the name of a program or a tool, never an argument.
pub fn source(tool: &str, command: Option<&str>) -> String {
    let clean = |raw: &str| -> String {
        raw.chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
            .skip_while(|c| !c.is_ascii_alphanumeric())
            .take(40)
            .collect()
    };
    let (name, usual) = match command {
        Some(command) => (
            super::shell::first_program(command).unwrap_or_default(),
            "shell",
        ),
        None => (tool.to_owned(), "mcp"),
    };
    let name = clean(&name);
    format!("hook.{}", if name.is_empty() { usual } else { &name })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_hold_no_arguments() {
        assert_eq!(
            source(
                "Bash",
                Some("TOKEN=secret curl -H 'Authorization: Bearer xyz' https://api.example/runs")
            ),
            "hook.curl"
        );
        assert_eq!(
            source("Bash", Some("gh api repos/AgentOSS-org/lyot/actions/runs")),
            "hook.gh"
        );
        assert_eq!(
            source("mcp__github__list_runs", None),
            "hook.mcp__github__list_runs"
        );
        assert_eq!(source("", None), "hook.mcp");
        assert_eq!(source("Bash", Some("")), "hook.shell");
    }

    #[test]
    fn what_an_agent_writes_above_a_result_is_known() {
        for (text, body) in [
            ("{\"a\":1}", "{\"a\":1}"),
            ("Output: {\"a\":1}", "{\"a\":1}"),
            ("Exit code: 0\nWall time: 0.1 seconds\nOutput:\n[1]", "[1]"),
            (
                "Command exited with code 0.\n\nCommand output:\n\n[1]",
                "[1]",
            ),
            ("name: x\nother: y\n", "name: x\nother: y\n"),
        ] {
            let (above, found) = lead(text).unwrap();
            assert_eq!(found, body);
            assert_eq!(format!("{above}{found}"), text);
        }
        assert!(lead("Exit code: 1\nOutput:\n[1]").is_err());
        assert!(lead("Command exited with code 127.\n\nCommand output:\n[1]").is_err());
    }
}
