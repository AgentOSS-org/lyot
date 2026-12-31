//! Zero-config PostToolUse hook for coding agents (`lyot hook install|status|uninstall|claude`).
//! Intercepts oversized structured tool outputs (JSON, JSONL, YAML, XML, TOML, CSV, TSV) before
//! they flood context, caches them locally, and returns a compact field-cost card with
//! ready-to-run `lyot replay` / `lyot show` commands.
use crate::{engine, read_file, read_input, store::Store};
use clap::{Args, Subcommand};
use rand::{RngCore, rngs::OsRng};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::{
    env,
    fmt::Write as _,
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
};

/// Default minimum token count before auto-guard intercepts a JSON response.
pub const DEFAULT_MIN_TOKENS: u32 = 2500;
/// Default local cache lifetime (hours) for intercepted responses.
pub const DEFAULT_CACHE_HOURS: u32 = 1;
/// Maximum payload size stored in SQLite history (matches store::history::KEPT_INPUT).
pub(crate) const MAX_CACHED_BYTES: usize = 2 * 1024 * 1024;
/// Maximum number of top fields shown in the compact auto-guard card.
const CARD_FIELDS: usize = 6;
/// Maximum number of extra field names listed in "Other fields".
const OTHER_FIELDS: usize = 16;
/// Claude Code PostToolUse matcher for shell and MCP tools.
const CLAUDE_MATCHER: &str = "Bash|PowerShell|mcp__.*";

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Install the automatic large-payload hook for Claude Code.
    #[command(
        after_help = "Adds a PostToolUse hook to ~/.claude/settings.json (or .claude/settings.local.json
with --project). Existing settings and other hooks are preserved.
  lyot hook install
  lyot hook install --min-tokens 4000
  lyot hook install --project"
    )]
    Install(Install),
    /// Remove Lyot's PostToolUse hook. Other settings and hooks stay intact.
    Uninstall(Uninstall),
    /// Show whether Lyot's Claude Code hook is installed.
    Status(Place),
    /// Handle one Claude Code PostToolUse event on stdin (invoked by Claude Code).
    #[command(hide = true)]
    Claude(Run),
}

#[derive(Debug, Args)]
pub struct Place {
    /// Use .claude/settings.local.json in the current folder instead of ~/.claude/settings.json.
    #[arg(long)]
    pub project: bool,
}

#[derive(Debug, Args)]
pub struct Install {
    #[command(flatten)]
    pub place: Place,
    /// Intercept structured outputs at or above this token count (default: 2500).
    #[arg(long, default_value_t = DEFAULT_MIN_TOKENS, value_parser = clap::value_parser!(u32).range(100..=1_000_000))]
    pub min_tokens: u32,
    /// Explicit path to the `lyot` executable to put in settings.json.
    #[arg(long, value_name = "PATH")]
    pub bin: Option<PathBuf>,
    /// Show what would change without modifying settings.json.
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Debug, Args)]
pub struct Uninstall {
    #[command(flatten)]
    pub place: Place,
    /// Show what would change without modifying settings.json.
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Debug, Args)]
pub struct Run {
    /// Intercept structured outputs at or above this token count.
    #[arg(long, default_value_t = DEFAULT_MIN_TOKENS, value_parser = clap::value_parser!(u32).range(100..=1_000_000))]
    pub min_tokens: u32,
}

#[derive(Debug, Serialize)]
struct StatusReport {
    agent: &'static str,
    path: String,
    state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    action: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    min_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cache_hours: Option<u32>,
}

pub fn execute(
    action: &Command,
    cache_hours: Option<u32>,
    workspace: &str,
    machine: bool,
) -> Result<String, String> {
    match action {
        Command::Install(args) => {
            install(args, cache_hours.unwrap_or(DEFAULT_CACHE_HOURS), machine)
        }
        Command::Uninstall(args) => uninstall(args, machine),
        Command::Status(place) => status(place, machine),
        Command::Claude(args) => run_claude(args, cache_hours, workspace),
    }
}

/// Check whether Lyot's user-level Claude Code hook is currently installed.
pub fn is_installed() -> Result<bool, String> {
    let path = settings_path(&Place { project: false })?;
    Ok(read_settings(&path)?
        .and_then(|obj| find_installed_command(&obj))
        .is_some())
}

/// Install or uninstall the user-level Claude Code hook using the same atomic code path.
pub fn set_enabled(enable: bool) -> Result<bool, String> {
    if enable {
        install(
            &Install {
                place: Place { project: false },
                min_tokens: DEFAULT_MIN_TOKENS,
                bin: None,
                dry_run: false,
            },
            DEFAULT_CACHE_HOURS,
            true,
        )?;
        Ok(true)
    } else {
        uninstall(
            &Uninstall {
                place: Place { project: false },
                dry_run: false,
            },
            true,
        )?;
        Ok(false)
    }
}

fn home() -> Result<PathBuf, String> {
    let names: &[&str] = if cfg!(windows) {
        &["USERPROFILE", "HOME"]
    } else {
        &["HOME"]
    };
    names
        .iter()
        .find_map(|n| env::var_os(n).filter(|v| !v.is_empty()))
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.is_dir())
        .ok_or_else(|| {
            format!(
                "Set {} to the full path of your home folder.",
                names.join(" or ")
            )
        })
}

fn settings_path(place: &Place) -> Result<PathBuf, String> {
    if place.project {
        let cwd = env::current_dir().map_err(|_| "Unable to read the current folder.")?;
        Ok(cwd.join(".claude").join("settings.local.json"))
    } else {
        Ok(home()?.join(".claude").join("settings.json"))
    }
}

fn check_no_symlink(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(format!(
            "Refusing to follow symlink at {}. Move it aside first.",
            path.display()
        )),
        Ok(_) | Err(_) => Ok(()),
    }
}

fn read_settings(path: &Path) -> Result<Option<Map<String, Value>>, String> {
    if let Some(parent) = path.parent() {
        check_no_symlink(parent)?;
    }
    check_no_symlink(path)?;
    match fs::read_to_string(path) {
        Ok(text) => {
            if text.trim().is_empty() {
                return Ok(Some(Map::new()));
            }
            let val: Value = serde_json::from_str(&text).map_err(|e| {
                format!(
                    "Cannot parse {} as JSON (line {}, column {}). Fix it before modifying hooks.",
                    path.display(),
                    e.line(),
                    e.column()
                )
            })?;
            let Value::Object(obj) = val else {
                return Err(format!("Expected a JSON object in {}.", path.display()));
            };
            Ok(Some(obj))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(format!("Unable to read {}.", path.display())),
    }
}

fn write_settings(path: &Path, obj: &Map<String, Value>) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "Invalid settings path.".to_owned())?;
    check_no_symlink(parent)?;
    fs::create_dir_all(parent).map_err(|_| format!("Unable to create {}.", parent.display()))?;
    check_no_symlink(path)?;

    let mut data = serde_json::to_string_pretty(&Value::Object(obj.clone()))
        .map_err(|_| "Unable to serialize settings.json.".to_owned())?;
    data.push('\n');

    let mut rand = [0u8; 6];
    OsRng
        .try_fill_bytes(&mut rand)
        .map_err(|_| "No randomness available for temporary file.".to_owned())?;
    let suffix: String = rand.iter().fold(String::with_capacity(12), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    });
    let tmp = parent.join(format!(".lyot-settings-{suffix}.tmp"));

    let write_res = (|| -> io::Result<()> {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            let mode = fs::metadata(path)
                .map(|m| m.permissions().mode() & 0o777)
                .unwrap_or(0o600);
            opts.mode(mode);
        }
        let mut file = opts.open(&tmp)?;
        file.write_all(data.as_bytes())?;
        file.sync_all()?;
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp);
        return Err(format!("Unable to write {}.", path.display()));
    }
    Ok(())
}

fn quote_cmd_bin(bin: &Path) -> String {
    let raw = bin.to_string_lossy();
    let plain = !raw.is_empty()
        && raw.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'/' | b'\\' | b'.' | b'-' | b'_' | b':')
        });
    if plain {
        raw.into_owned()
    } else if cfg!(windows) {
        format!("\"{}\"", raw.replace('"', "\\\""))
    } else {
        engine::shell(&raw)
    }
}

fn hook_command(args: &Install, cache_hours: u32) -> Result<String, String> {
    let bin = match &args.bin {
        Some(path) => path.clone(),
        None => env::current_exe().unwrap_or_else(|_| PathBuf::from("lyot")),
    };
    let mut cmd = format!("{} hook claude", quote_cmd_bin(&bin));
    if args.min_tokens != DEFAULT_MIN_TOKENS {
        let _ = write!(cmd, " --min-tokens {}", args.min_tokens);
    }
    if cache_hours != DEFAULT_CACHE_HOURS {
        let _ = write!(cmd, " --cache-hours {cache_hours}");
    }
    Ok(cmd)
}

fn is_lyot_hook_cmd(command: &str) -> bool {
    let lower = command.to_ascii_lowercase();
    lower.contains(" hook claude") && lower.contains("lyot")
}

fn is_lyot_entry(entry: &Value) -> bool {
    entry
        .get("hooks")
        .and_then(Value::as_array)
        .is_some_and(|hooks| {
            hooks.iter().any(|h| {
                h.get("command")
                    .and_then(Value::as_str)
                    .is_some_and(is_lyot_hook_cmd)
            })
        })
}

fn find_installed_command(obj: &Map<String, Value>) -> Option<String> {
    obj.get("hooks")?
        .get("PostToolUse")?
        .as_array()?
        .iter()
        .find_map(|entry| {
            entry.get("hooks")?.as_array()?.iter().find_map(|h| {
                let cmd = h.get("command")?.as_str()?;
                is_lyot_hook_cmd(cmd).then(|| cmd.to_owned())
            })
        })
}

fn parse_cmd_flag<T: std::str::FromStr>(cmd: &str, flag: &str) -> Option<T> {
    let mut parts = cmd.split_whitespace();
    while let Some(part) = parts.next() {
        if part == flag {
            return parts.next()?.parse().ok();
        }
        if let Some(rest) = part.strip_prefix(&format!("{flag}=")) {
            return rest.parse().ok();
        }
    }
    None
}

fn install(args: &Install, cache_hours: u32, machine: bool) -> Result<String, String> {
    let path = settings_path(&args.place)?;
    let mut root = read_settings(&path)?.unwrap_or_default();
    let desired = hook_command(args, cache_hours)?;
    let new_entry = json!({
        "matcher": CLAUDE_MATCHER,
        "hooks": [
            {
                "type": "command",
                "command": desired,
                "timeout": 10
            }
        ]
    });

    let existing_cmd = find_installed_command(&root);
    let action = match existing_cmd.as_deref() {
        Some(prev) if prev == desired => {
            if args.dry_run {
                "would_keep"
            } else {
                "kept"
            }
        }
        Some(_) => {
            if args.dry_run {
                "would_update"
            } else {
                "updated"
            }
        }
        None => {
            if args.dry_run {
                "would_install"
            } else {
                "installed"
            }
        }
    };

    if !args.dry_run && action != "kept" {
        let hooks = root
            .entry("hooks")
            .or_insert_with(|| Value::Object(Map::new()));
        let Value::Object(hooks_map) = hooks else {
            return Err(format!(
                "Expected \"hooks\" to be an object in {}.",
                path.display()
            ));
        };
        let post = hooks_map
            .entry("PostToolUse")
            .or_insert_with(|| Value::Array(Vec::new()));
        let Value::Array(list) = post else {
            return Err(format!(
                "Expected \"hooks.PostToolUse\" to be an array in {}.",
                path.display()
            ));
        };
        if let Some(slot) = list.iter_mut().find(|e| is_lyot_entry(e)) {
            *slot = new_entry;
        } else {
            list.push(new_entry);
        }
        write_settings(&path, &root)?;
    }

    let report = StatusReport {
        agent: "claude",
        path: path.display().to_string(),
        state: "installed",
        action: Some(action),
        command: Some(desired),
        min_tokens: Some(args.min_tokens),
        cache_hours: Some(cache_hours),
    };
    if machine {
        serde_json::to_string(&report).map_err(|_| "Unable to serialize status.".into())
    } else {
        Ok(format!(
            "Claude Code PostToolUse hook {action} in {}\nIntercepts structured tool output (JSON, JSONL, YAML, XML, TOML, CSV) >= {} tokens (cached locally for {cache_hours}h).\nStart a new Claude Code session to activate. Remove with: lyot hook uninstall{}",
            report.path,
            args.min_tokens,
            if args.place.project { " --project" } else { "" }
        ))
    }
}

fn uninstall(args: &Uninstall, machine: bool) -> Result<String, String> {
    let path = settings_path(&args.place)?;
    let Some(mut root) = read_settings(&path)? else {
        let report = StatusReport {
            agent: "claude",
            path: path.display().to_string(),
            state: "absent",
            action: Some(if args.dry_run { "would_skip" } else { "absent" }),
            command: None,
            min_tokens: None,
            cache_hours: None,
        };
        return if machine {
            serde_json::to_string(&report).map_err(|_| "Unable to serialize status.".into())
        } else {
            Ok(format!("No Lyot hook found in {}.", report.path))
        };
    };

    let had = find_installed_command(&root).is_some();
    let action = match (had, args.dry_run) {
        (true, true) => "would_remove",
        (true, false) => "removed",
        (false, true) => "would_skip",
        (false, false) => "absent",
    };

    if had && !args.dry_run {
        if let Some(Value::Object(hooks_map)) = root.get_mut("hooks") {
            if let Some(Value::Array(list)) = hooks_map.get_mut("PostToolUse") {
                list.retain(|entry| !is_lyot_entry(entry));
                if list.is_empty() {
                    hooks_map.remove("PostToolUse");
                }
            }
            if hooks_map.is_empty() {
                root.remove("hooks");
            }
        }
        write_settings(&path, &root)?;
    }

    let report = StatusReport {
        agent: "claude",
        path: path.display().to_string(),
        state: "absent",
        action: Some(action),
        command: None,
        min_tokens: None,
        cache_hours: None,
    };
    if machine {
        serde_json::to_string(&report).map_err(|_| "Unable to serialize status.".into())
    } else if had {
        Ok(format!(
            "Claude Code PostToolUse hook {action} from {}.",
            report.path
        ))
    } else {
        Ok(format!("No Lyot hook found in {}.", report.path))
    }
}

fn status(place: &Place, machine: bool) -> Result<String, String> {
    let path = settings_path(place)?;
    let installed = read_settings(&path)?.and_then(|obj| find_installed_command(&obj));
    let (state, min_tokens, cache_hours) = match &installed {
        Some(cmd) => (
            "installed",
            Some(parse_cmd_flag(cmd, "--min-tokens").unwrap_or(DEFAULT_MIN_TOKENS)),
            Some(parse_cmd_flag(cmd, "--cache-hours").unwrap_or(DEFAULT_CACHE_HOURS)),
        ),
        None => ("absent", None, None),
    };
    let report = StatusReport {
        agent: "claude",
        path: path.display().to_string(),
        state,
        action: None,
        command: installed,
        min_tokens,
        cache_hours,
    };
    if machine {
        serde_json::to_string(&report).map_err(|_| "Unable to serialize status.".into())
    } else if let Some(cmd) = &report.command {
        Ok(format!(
            "Claude Code hook: installed ({})\n  command: {cmd}\n  threshold: {} tokens, cache: {}h",
            report.path,
            report.min_tokens.unwrap_or(DEFAULT_MIN_TOKENS),
            report.cache_hours.unwrap_or(DEFAULT_CACHE_HOURS)
        ))
    } else {
        Ok(format!(
            "Claude Code hook: absent ({})\nInstall with: lyot hook install{}",
            report.path,
            if place.project { " --project" } else { "" }
        ))
    }
}

fn is_shell_tool(tool: &str) -> bool {
    matches!(tool, "Bash" | "PowerShell")
}

/// Whether a shell command already invokes `lyot` (so we never intercept `lyot replay`,
/// `lyot raw`, `lyot show`, `lyot try`, or pipelines already ending in `lyot`).
fn invokes_lyot(command: &str) -> bool {
    for segment in command.split(['|', ';', '\n']) {
        for piece in segment.split("&&") {
            let mut words = piece.split_whitespace();
            for word in &mut words {
                if word.contains('=')
                    && !word.starts_with('=')
                    && !word.starts_with('-')
                    && !word.contains('/')
                    && !word.contains('\\')
                {
                    continue;
                }
                let cleaned = word.trim_matches(['"', '\'']);
                let base = Path::new(cleaned)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(cleaned);
                if base.eq_ignore_ascii_case("lyot") || base.eq_ignore_ascii_case("lyot.exe") {
                    return true;
                }
                break;
            }
        }
    }
    false
}

/// Derive a clean, secret-free source label for usage tracking (`hook.gh`, `hook.kubectl`, etc.).
fn hook_source(tool: &str, input: Option<&Value>) -> String {
    let sanitize = |raw: &str| -> String {
        let mut s: String = raw
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
            .take(40)
            .collect();
        while s.starts_with(['.', '_', '-']) {
            s.remove(0);
        }
        s
    };
    if is_shell_tool(tool) {
        if let Some(cmd) = input.and_then(|v| v.get("command")).and_then(Value::as_str) {
            for word in cmd.split_whitespace() {
                if word.contains('=') && !word.starts_with('-') {
                    continue;
                }
                let cleaned = word.trim_matches(['"', '\'']);
                let base = Path::new(cleaned)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(cleaned);
                let safe = sanitize(base);
                if !safe.is_empty() {
                    return format!("hook.{safe}");
                }
                break;
            }
        }
        return "hook.shell".into();
    }
    let safe = sanitize(tool);
    if safe.is_empty() {
        "hook.mcp".into()
    } else {
        format!("hook.{safe}")
    }
}

enum Extracted {
    Shell {
        text: String,
        persisted: Option<PathBuf>,
        rest: Map<String, Value>,
    },
    McpString {
        text: String,
    },
    McpBlock {
        text: String,
        block: Map<String, Value>,
    },
}

impl Extracted {
    fn text(&self) -> &str {
        match self {
            Self::Shell { text, .. } | Self::McpString { text } | Self::McpBlock { text, .. } => {
                text
            }
        }
    }

    fn persisted(&self) -> Option<&Path> {
        match self {
            Self::Shell { persisted, .. } => persisted.as_deref(),
            Self::McpString { .. } | Self::McpBlock { .. } => None,
        }
    }

    fn into_updated(self, replacement: String) -> Value {
        match self {
            Self::Shell { mut rest, .. } => {
                rest.insert("stdout".into(), Value::String(replacement));
                Value::Object(rest)
            }
            Self::McpString { .. } => Value::String(replacement),
            Self::McpBlock { mut block, .. } => {
                block.insert("text".into(), Value::String(replacement));
                Value::Array(vec![Value::Object(block)])
            }
        }
    }
}

fn extract_response(tool: &str, response: &Value) -> Option<Extracted> {
    if !is_shell_tool(tool) {
        if let Some(s) = response.as_str() {
            if s.starts_with("Error: result (") && s.contains("exceeds maximum allowed tokens") {
                return None;
            }
            return Some(Extracted::McpString { text: s.to_owned() });
        }
        let arr = response.as_array()?;
        if arr.len() != 1 {
            return None;
        }
        let block = arr[0].as_object()?;
        if block.get("type").and_then(Value::as_str) != Some("text") {
            return None;
        }
        let text = block.get("text").and_then(Value::as_str)?.to_owned();
        return Some(Extracted::McpBlock {
            text,
            block: block.clone(),
        });
    }

    let obj = response.as_object()?;
    let stdout = obj.get("stdout").and_then(Value::as_str)?;
    if obj.get("interrupted").and_then(Value::as_bool) == Some(true)
        || obj.get("isImage").and_then(Value::as_bool) == Some(true)
        || obj.get("backgroundTaskId").is_some_and(|v| !v.is_null())
    {
        return None;
    }
    let mut rest = obj.clone();
    let persisted_path = rest
        .remove("persistedOutputPath")
        .and_then(|v| v.as_str().map(PathBuf::from));
    let persisted_size = rest.remove("persistedOutputSize").and_then(|v| v.as_u64());

    if let Some(path) = persisted_path {
        let meta = fs::symlink_metadata(&path).ok()?;
        if !meta.is_file() || meta.len() > engine::INPUT_LIMIT as u64 {
            return None;
        }
        if let Some(expected) = persisted_size
            && meta.len() != expected
        {
            return None;
        }
        let full = read_file(&path).ok()?;
        if !full.starts_with(stdout.trim_end()) {
            return None;
        }
        return Some(Extracted::Shell {
            text: full,
            persisted: Some(path),
            rest,
        });
    }

    Some(Extracted::Shell {
        text: stdout.to_owned(),
        persisted: None,
        rest,
    })
}

fn explicit_route(tool: &str, input: Option<&Value>) -> Option<String> {
    let raw = env::var("LYOT_ROUTES").ok()?;
    let routes: Value = serde_json::from_str(&raw).ok()?;
    let entry = routes.get(tool)?;
    if is_shell_tool(tool) {
        let cmd = input?.get("command")?.as_str()?;
        entry.get(cmd)?.as_str().map(str::to_owned)
    } else if tool.starts_with("mcp__") {
        entry.as_str().map(str::to_owned)
    } else {
        None
    }
}

fn format_commas(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

pub(crate) fn render_card(
    costs: &engine::Costs,
    run_id: Option<&str>,
    persisted: Option<&Path>,
    cache_hours: u32,
) -> String {
    let mut out = String::new();
    let fmt = costs.input_format.unwrap_or("JSON");
    match (run_id, persisted) {
        (Some(id), _) => {
            let _ = writeln!(
                out,
                "[Lyot intercepted a {}-token {fmt} response, cached locally as run {id} ({cache_hours}h)]",
                format_commas(costs.input_tokens)
            );
        }
        (None, Some(path)) => {
            let _ = writeln!(
                out,
                "[Lyot intercepted a {}-token {fmt} response, saved at {}]",
                format_commas(costs.input_tokens),
                path.display()
            );
        }
        (None, None) => {}
    }

    let where_at = if costs.rows.is_empty() {
        String::new()
    } else {
        format!(" at {}", costs.rows)
    };
    let noun = if costs.records == 1 {
        "record"
    } else {
        "records"
    };
    let _ = writeln!(
        out,
        "{} {noun}{where_at} ({} fields).\n",
        format_commas(costs.records),
        costs.field_count
    );

    if !costs.fields.is_empty() {
        let top: Vec<_> = costs.fields.iter().take(CARD_FIELDS).collect();
        let name_w = top
            .iter()
            .flat_map(|f| {
                std::iter::once(f.name.len())
                    .chain(f.inside.iter().take(1).map(|i| i.name.len() + 2))
            })
            .max()
            .unwrap_or(5)
            .clamp(5, 36);
        let _ = writeln!(out, "{:<name_w$}  {:>8}  SHARE", "FIELD", "TOKENS");
        for field in &top {
            let pct = if costs.input_tokens > 0 {
                (field.tokens as f64 / costs.input_tokens as f64) * 100.0
            } else {
                0.0
            };
            let _ = writeln!(
                out,
                "{:<name_w$}  {:>8}  {:>4.1}%",
                field.name,
                format_commas(field.tokens),
                pct
            );
            for inner in field.inside.iter().take(1) {
                let ipct = if costs.input_tokens > 0 {
                    (inner.tokens as f64 / costs.input_tokens as f64) * 100.0
                } else {
                    0.0
                };
                let label = format!("  {}", inner.name);
                let _ = writeln!(
                    out,
                    "{:<name_w$}  {:>8}  {:>4.1}%",
                    label,
                    format_commas(inner.tokens),
                    ipct
                );
            }
        }
        let extra: Vec<_> = costs
            .fields
            .iter()
            .skip(CARD_FIELDS)
            .take(OTHER_FIELDS)
            .map(|f| f.name.as_str())
            .collect();
        if !extra.is_empty() {
            let more = costs.fields.len().saturating_sub(CARD_FIELDS + extra.len());
            let tail = if more > 0 {
                format!(" (+{more} more)")
            } else {
                String::new()
            };
            let _ = writeln!(out, "\nOther fields: {}{tail}", extra.join(", "));
        }
    }

    if !costs.outside_keys.is_empty() {
        let _ = writeln!(
            out,
            "Top-level keys (--retain): {}",
            costs.outside_keys.join(", ")
        );
    }
    if !costs.other_lists.is_empty() {
        let lists: Vec<_> = costs
            .other_lists
            .iter()
            .take(5)
            .map(|l| format!("{} ({})", l.rows, l.records))
            .collect();
        let _ = writeln!(out, "Other lists (--rows): {}", lists.join(", "));
    }

    let suggested_flags = costs.suggestion.as_ref().map_or_else(
        || {
            if costs.rows.is_empty() {
                "--keep FIELD1,FIELD2".to_owned()
            } else {
                format!("--rows {} --keep FIELD1,FIELD2", engine::shell(&costs.rows))
            }
        },
        |s| {
            let mut flags = String::new();
            if !costs.rows.is_empty() {
                let _ = write!(flags, "--rows {} ", engine::shell(&costs.rows));
            }
            let _ = write!(flags, "--keep {}", engine::shell(&s.keep.join(",")));
            flags
        },
    );

    out.push('\n');
    if let Some(id) = run_id {
        let _ = writeln!(
            out,
            "Read only the fields you need (cached locally, does not re-run the command):"
        );
        let _ = writeln!(out, "  lyot replay {id} {suggested_flags}");
        let sample_ptr = if costs.rows.is_empty() {
            "/0/FIELD".to_owned()
        } else {
            format!("{}/0/FIELD", costs.rows)
        };
        let _ = writeln!(out, "Single path: lyot show {id} {sample_ptr}");
        let label = format!("Full {fmt}:");
        let _ = write!(out, "{label:<13}lyot raw {id}");
    } else if let Some(path) = persisted {
        let quoted = engine::shell(&path.to_string_lossy());
        let _ = writeln!(
            out,
            "Read only the fields you need (reads saved file, does not re-run the command):"
        );
        let _ = write!(out, "  lyot --stateless {suggested_flags} {quoted}");
    }
    out
}

fn emit_updated(updated: &Value) -> Result<String, String> {
    serde_json::to_string(&json!({
        "hookSpecificOutput": {
            "hookEventName": "PostToolUse",
            "updatedToolOutput": updated,
        }
    }))
    .map_err(|_| "Unable to serialize hook response.".into())
}

fn run_claude(args: &Run, cache_hours_opt: Option<u32>, workspace: &str) -> Result<String, String> {
    let raw_event = match read_input() {
        Ok(s) => s,
        Err(_) => return Ok(String::new()),
    };
    let Ok(event) = serde_json::from_str::<Value>(&raw_event) else {
        return Ok(String::new());
    };
    if event.get("hook_event_name").and_then(Value::as_str) != Some("PostToolUse") {
        return Ok(String::new());
    }
    let Some(tool) = event.get("tool_name").and_then(Value::as_str) else {
        return Ok(String::new());
    };
    let tool_input = event.get("tool_input");
    if is_shell_tool(tool)
        && tool_input
            .and_then(|v| v.get("command"))
            .and_then(Value::as_str)
            .is_some_and(invokes_lyot)
    {
        return Ok(String::new());
    }
    let Some(response) = event.get("tool_response") else {
        return Ok(String::new());
    };
    let Some(extracted) = extract_response(tool, response) else {
        return Ok(String::new());
    };

    // 1. Optional explicit LYOT_ROUTES profile mode (backward-compatible with integrations/claude-code.mjs).
    if let Some(source) = explicit_route(tool, tool_input) {
        let Ok(db) = Store::open(workspace) else {
            return Ok(String::new());
        };
        let Ok(snapshot) = db.snapshot(&source) else {
            return Ok(String::new());
        };
        let stamp = snapshot.stamp();
        let profile = snapshot.profile.map(|n| n.profile).unwrap_or_default();
        let hours = env::var("LYOT_CACHE_HOURS")
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
            .filter(|&h| h <= 720)
            .unwrap_or(0);
        let Ok((out, _)) = engine::present(
            extracted.text(),
            &profile,
            snapshot.guard.as_ref().map(|g| &g.shape),
            false,
        ) else {
            return Ok(String::new());
        };
        let _ = db.record_checked(
            &source,
            extracted.text(),
            &out,
            &profile,
            Some(hours),
            stamp,
        );
        if out.text == extracted.text() {
            return Ok(String::new());
        }
        return emit_updated(&extracted.into_updated(out.text));
    }

    // 2. Zero-config auto-guard mode.
    let min_tokens = env::var("LYOT_HOOK_MIN_TOKENS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|&n| n >= 100)
        .unwrap_or(args.min_tokens as usize);
    let cache_hours = env::var("LYOT_CACHE_HOURS")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .filter(|&h| h <= 720)
        .unwrap_or_else(|| cache_hours_opt.unwrap_or(DEFAULT_CACHE_HOURS));

    if !engine::looks_structured_for_hook(extracted.text()) {
        return Ok(String::new());
    }
    // 1 token is at least 1 byte, so shorter payloads can never meet min_tokens.
    if extracted.text().len() < min_tokens {
        return Ok(String::new());
    }

    let Ok(costs) = engine::costs_at(extracted.text(), None) else {
        return Ok(String::new());
    };
    if costs.input_tokens < min_tokens {
        return Ok(String::new());
    }

    let can_cache = cache_hours > 0 && extracted.text().len() <= MAX_CACHED_BYTES;
    let persisted = extracted.persisted().map(Path::to_path_buf);
    if !can_cache && persisted.is_none() {
        // Never withhold a payload that the agent cannot recover locally.
        return Ok(String::new());
    }

    let source = hook_source(tool, tool_input);
    let preview_card = render_card(
        &costs,
        can_cache.then_some("0000000000000000"),
        persisted.as_deref(),
        cache_hours,
    );
    let Ok(card_tokens) = engine::tokens(&preview_card, "o200k_base") else {
        return Ok(String::new());
    };
    if card_tokens >= costs.input_tokens {
        return Ok(String::new());
    }

    let record_out = engine::Output {
        text: preview_card,
        format: "hook".into(),
        input_format: costs.input_format.unwrap_or("JSON"),
        input_tokens: costs.input_tokens,
        output_tokens: card_tokens,
        fields: costs.fields.iter().map(|f| f.name.clone()).collect(),
        omitted: Vec::new(),
        notes: Vec::new(),
        warnings: Vec::new(),
    };
    let profile = engine::Profile::default();

    let run_id = if can_cache {
        let Ok(db) = Store::open(workspace) else {
            // Fall back to persisted file if DB cannot open (e.g. sandboxed dir).
            if persisted.is_some() {
                let card = render_card(&costs, None, persisted.as_deref(), cache_hours);
                return emit_updated(&extracted.into_updated(card));
            }
            return Ok(String::new());
        };
        match db.record(
            &source,
            extracted.text(),
            &record_out,
            &profile,
            Some(cache_hours),
        ) {
            Ok(entry) if entry.cached => Some(entry.id),
            _ if persisted.is_some() => None,
            _ => return Ok(String::new()),
        }
    } else {
        if let Ok(db) = Store::open(workspace) {
            let _ = db.record(&source, extracted.text(), &record_out, &profile, Some(0));
        }
        None
    };

    let card = render_card(&costs, run_id.as_deref(), persisted.as_deref(), cache_hours);
    emit_updated(&extracted.into_updated(card))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invokes_lyot_avoids_loops_without_false_positives() {
        assert!(invokes_lyot("lyot replay abc123 --keep id"));
        assert!(invokes_lyot("lyot raw abc123"));
        assert!(invokes_lyot("/home/user/.local/bin/lyot show abc123 /0/id"));
        assert!(invokes_lyot("LYOT_WORKSPACE=test lyot try data.json"));
        assert!(invokes_lyot("gh api repos/o/r | lyot --keep id,name"));
        assert!(invokes_lyot("cd /tmp && lyot stats"));
        assert!(!invokes_lyot("gh api repos/AgentOSS-org/lyot/actions/runs"));
        assert!(!invokes_lyot("cat lyot.json"));
        assert!(!invokes_lyot("kubectl get pods -o json"));
    }

    #[test]
    fn hook_source_strips_arguments_and_secrets() {
        let input = json!({"command": "TOKEN=secret curl -H 'Authorization: Bearer xyz' https://api.example/runs"});
        assert_eq!(hook_source("Bash", Some(&input)), "hook.curl");
        let gh = json!({"command": "gh api repos/AgentOSS-org/lyot/actions/runs"});
        assert_eq!(hook_source("Bash", Some(&gh)), "hook.gh");
        assert_eq!(
            hook_source("mcp__github__list_runs", None),
            "hook.mcp__github__list_runs"
        );
    }
}
