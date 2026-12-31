//! Lyot's CLI.
#![forbid(unsafe_code)]
mod agent;
mod args;
mod discover;
mod harnesses;
mod hello;
mod hook;
mod moment;
use lyot::{engine, store};
mod profiles;
mod runner;
mod schema;
mod skill_install;
mod stats_card;
mod terminal;
mod update;
mod usage;
use args::{Action, Cli, Edit};
use clap::error::ErrorKind;
use engine::{Output, Profile};
use serde::Serialize;
use serde_json::json;
use std::{
    collections::BTreeMap,
    env,
    fmt::Write as _,
    fs::File,
    io::{self, IsTerminal, Read, Write},
    path::Path,
    process::ExitCode,
};
use store::{Entry, Store};

const BLOCKED: &str = "Ambiguous saved rule. Choose an explicit --source for this JSON shape or use --stateless. No command ran.";
const BAD_NAME: &str =
    "Choose a short source name using letters, digits, dots, underscores and hyphens.";
const NO_INPUT: &str = "No JSON on stdin.";
const INBOX: &str = include_str!("../examples/inbox.json");
const GUIDE: &str = include_str!("../skills/lyot/SKILL.md");

fn valid_name(s: &str) -> bool {
    s.len() <= 96
        && s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
fn agent_label(explicit: Option<&str>) -> Result<Option<String>, String> {
    let name = match explicit {
        Some(v) => Some(v.to_owned()),
        None => lyot::compat::local("AGENT")
            .map(|v| v.into_string().map_err(|_| "Invalid LYOT_AGENT."))
            .transpose()?,
    };
    if name.as_deref().is_some_and(|v| !valid_name(v)) {
        return Err("Invalid agent label. Use a short public name like triage.".into());
    }
    Ok(name)
}
/// Read JSON text up to the limit, even from something that never ends.
fn read_json(from: impl Read, unreadable: &str, empty: &str) -> Result<String, String> {
    let mut data = Vec::new();
    from.take((engine::INPUT_LIMIT + 1) as u64)
        .read_to_end(&mut data)
        .map_err(|_| unreadable)?;
    if data.len() > engine::INPUT_LIMIT {
        return Err(engine::TOO_LARGE.into());
    }
    if data.iter().all(u8::is_ascii_whitespace) {
        return Err(empty.into());
    }
    engine::text(data).ok_or_else(|| "Supply UTF-8 JSON.".into())
}
fn read_input() -> Result<String, String> {
    let empty = if cfg!(windows) {
        "No JSON on stdin. Pipe a command that prints JSON, such as type data.json | lyot."
    } else {
        "No JSON on stdin. Pipe a command that prints JSON, or redirect a file with < data.json."
    };
    read_json(io::stdin().lock(), "Unable to read stdin.", empty)
}
/// Opening a named pipe waits until somebody writes to it, which may be never.
/// Give a writer that starts at the same time a moment, then stop waiting.
fn open_soon(path: &Path) -> io::Result<File> {
    if path.is_file() {
        return File::open(path);
    }
    let (send, opened) = std::sync::mpsc::channel();
    let path = path.to_owned();
    // If it never returns, this thread ends with the program.
    std::thread::Builder::new().spawn(move || send.send(File::open(path)))?;
    opened
        .recv_timeout(std::time::Duration::from_secs(10))
        .map_err(|_| io::ErrorKind::TimedOut)?
}
/// Read a file that somebody named, as the shell would with <. Links, pipes
/// and /dev/stdin work too. Errors never repeat the path or the contents.
fn read_file(path: &Path) -> Result<String, String> {
    // Systems differ in whether a folder fails to open or to read.
    if path.is_dir() {
        return Err("That is a folder. Name one JSON file, as in lyot try data.json.".into());
    }
    let unreadable = "Unable to read that file. Check its permissions.";
    let file = open_soon(path).map_err(|e| match e.kind() {
        io::ErrorKind::TimedOut => {
            "Nothing writes to that pipe. Start the command that fills it, then try again."
        }
        io::ErrorKind::NotFound => "No file has that name. Check the path.",
        _ => unreadable,
    })?;
    read_json(file, unreadable, "That file is empty.")
}
/// Finish the suggested command, so that it reads the same file.
fn reading(command: &str, path: &Path) -> String {
    let name = path
        .to_str()
        .filter(|name| !name.contains(engine::unsafe_char))
        .map_or_else(|| "FILE".into(), engine::shell);
    if cfg!(windows) {
        format!("type {name} | {command}")
    } else {
        format!("{command} < {name}")
    }
}
fn encoded<T: Serialize>(value: &T, machine: bool) -> Result<String, String> {
    if machine {
        serde_json::to_string(value)
    } else {
        serde_json::to_string_pretty(value)
    }
    .map_err(|_| "Unable to serialize the result.".into())
}
/// A warning as people read it. Advice says what it is.
fn noted(warning: &str) -> String {
    if warning.starts_with("Hint:") {
        warning.into()
    } else {
        format!("Note: {warning}")
    }
}
fn view(
    opts: &Cli,
    source: &str,
    output: Output,
    entry: Option<&Entry>,
    kept: Option<&Kept>,
) -> Result<String, String> {
    if opts.stats || (!opts.json && entry.is_some_and(|e| e.cached)) {
        let id = entry.map_or("stateless", |e| e.id.as_str());
        let _ = writeln!(
            io::stderr().lock(),
            "{source} · {} · {} → {} tokens · {id}",
            output.format,
            output.input_tokens,
            output.output_tokens
        );
    }
    if !opts.json {
        for warning in &output.warnings {
            let _ = writeln!(io::stderr().lock(), "{}", noted(warning));
        }
    }
    if opts.json {
        let mut reply = json!({"source":source,"entry":entry,"output":output});
        if let Some(kept) = kept {
            reply["saved"] = json!(kept);
            reply["saved"]["next"] = json!(kept.next(opts));
        }
        encoded(&reply, true)
    } else {
        Ok(output.text)
    }
}
struct Resolution {
    matched: runner::Match,
    stamp: store::Stamp,
    guard: Option<store::Guard>,
    version: Option<i64>,
    profile: Profile,
}
impl Resolution {
    fn new(
        opts: &Cli,
        db: Option<&Store>,
        argv: &[std::ffi::OsString],
        positional_file: bool,
    ) -> Result<Self, String> {
        let named = opts
            .source
            .as_deref()
            .or_else(|| (!positional_file).then_some(opts.name.as_deref()).flatten());
        // A filter that is being saved counts for its new name. What that name
        // held before is replaced, so it must not shape this view.
        let replacing = named.is_none() && opts.save.is_some();
        let matched = match named.or(opts.save.as_deref()) {
            Some(key) => runner::Match::explicit(key),
            None if argv.is_empty() => runner::Match::stdin(),
            None => runner::source(argv),
        };
        if !valid_name(&matched.key) {
            return Err(BAD_NAME.into());
        }
        let snapshot = match db {
            Some(db) => db.snapshot(&matched.key)?,
            None => store::Snapshot {
                profile: None,
                guard: None,
            },
        };
        let stamp = snapshot.stamp();
        let stored = snapshot.profile;
        let stored = stored.filter(|_| opts.rules.is_none() && !replacing);
        let version = stored.as_ref().map(|n| n.version);
        let profile = profiles::apply(opts, stored.map(|n| n.profile).unwrap_or_default())?;
        Ok(Self {
            matched,
            stamp,
            guard: snapshot.guard,
            version,
            profile,
        })
    }
    fn inferred(&self) -> bool {
        self.matched.kind == "operation"
    }
    fn blocked(&self) -> bool {
        self.matched.ambiguous() && (self.version.is_some() || self.guard.is_some())
    }
    fn explain(&self, opts: &Cli, db: Option<&Store>, workspace: &str) -> Result<String, String> {
        let origin = if opts.rules.is_some() {
            "rules-file"
        } else if self.version.is_some() {
            "local"
        } else {
            "defaults"
        };
        if let Some(db) = db
            && let Some(version) = self.version
        {
            let note = db.latest_changes(&self.matched.key)?;
            if note["version"] != version {
                return Err("Profile conflict. Resolve again.".into());
            }
        }
        let reason = if self.blocked() {
            Some("Choose --source for this JSON shape before running.")
        } else {
            None
        };
        encoded(
            &json!({"workspace":workspace,"source":self.matched.key,"match":self.matched.kind,"origin":origin,
            "version":self.version,"guard":self.guard.as_ref().map(|g| g.id),"format":self.profile.format,"blocked":self.blocked(),"hint":reason}),
            opts.json,
        )
    }
}
fn risky_omission(out: &Output) -> bool {
    out.omitted.iter().any(|path| {
        path.split('/').any(|part| {
            matches!(
                part.to_ascii_lowercase().as_str(),
                "warning"
                    | "warnings"
                    | "error"
                    | "errors"
                    | "has_more"
                    | "hasmore"
                    | "next_cursor"
                    | "nextcursor"
                    | "next_page"
                    | "nextpagetoken"
            )
        })
    })
}
/// Add the field names that do exist, so a script or an agent can correct the
/// selection too. They come from input the caller already has, without values.
fn explain_as(input: &str, profile: &Profile, error: String, hint: engine::InputFormat) -> String {
    let selection = ["Missing field at", "Missing top-level", "The rows pointer"];
    if !selection.iter().any(|start| error.starts_with(start)) {
        return error;
    }
    match engine::guide_as(input, profile, hint) {
        Some(guide) => format!("{error}\n{guide}"),
        None => error,
    }
}

const DRIFTED: &str = "Do not rerun a consuming command. Inspect a saved response. Verify field meaning before repair.";
/// The same for a view of a named source. A new shape can also take away what
/// the filter reads, and then the filter needs a change as well.
fn explain_drift_as(
    input: &str,
    profile: &Profile,
    error: String,
    source: &str,
    hint: engine::InputFormat,
) -> String {
    let error = explain_as(input, profile, error, hint);
    let drift = error.starts_with("Schema drift detected");
    let error = engine::drifted(error, source);
    match engine::absent_as(input, profile, hint).filter(|_| drift) {
        Some(lost) => format!("{error}\n{lost}\n{DRIFTED}"),
        None => error,
    }
}

fn input_hint(opts: &Cli, path: Option<&Path>) -> engine::InputFormat {
    opts.input
        .or_else(|| path.and_then(engine::InputFormat::from_extension))
        .unwrap_or(engine::InputFormat::Auto)
}

/// Preserve the full source in the cache. Each time a parser sees just
/// the inner document, show the removed status lines on stderr.
fn document(input: &str, mixed: bool) -> Result<&str, String> {
    if !mixed {
        return Ok(input);
    }
    let span = engine::mixed_document(input)?;
    for (side, lines) in [
        ("before", &input[..span.start]),
        ("after", &input[span.end..]),
    ] {
        for line in lines.lines().filter(|s| !s.trim().is_empty()) {
            let mut safe = String::new();
            for c in line.chars() {
                if engine::unsafe_char(c) {
                    safe.extend(c.escape_default());
                } else {
                    safe.push(c);
                }
            }
            let _ = writeln!(
                io::stderr().lock(),
                "Note: --mixed removed {side} document: {safe}"
            );
        }
    }
    Ok(&input[span])
}

enum Positional {
    None,
    Stdin(String),
    File(String, std::path::PathBuf),
}

/// A saved filter takes precedence. Otherwise an existing file is
/// always read regardless of argument order or piped input.
fn check_positional(opts: &Cli, db: Option<&Store>) -> Result<Positional, String> {
    let Some(name) = opts.name.as_deref() else {
        return Ok(Positional::None);
    };
    if opts.rules.is_none()
        && let Some(db) = db.filter(|_| valid_name(name))
    {
        let saved = db.snapshot(name)?;
        if saved.profile.is_some() || saved.guard.is_some() {
            if !opts.trailing {
                return Ok(Positional::None);
            }
            let input = read_input()?;
            if engine::mentions_as(&input, name, input_hint(opts, None)) {
                return Err(both(opts, name));
            }
            return Ok(Positional::Stdin(input));
        }
    }
    let path = Path::new(name);
    if path.is_file() {
        return Ok(Positional::File(read_file(path)?, path.to_path_buf()));
    }
    if name.contains(['/', '\\']) {
        return Err("No file has that name. Check the path.".into());
    }
    if opts.rules.is_some() {
        return Ok(Positional::None);
    }
    // With input piped in, a label may share its name with a file. A path
    // cannot be a label.
    if opts.selects() && !opts.trailing && valid_name(name) && !io::stdin().is_terminal() {
        return Ok(Positional::None);
    }
    if !opts.trailing {
        return Ok(Positional::None);
    }
    let mut hint = String::new();
    if let Some(names) = joined(opts.keep.as_ref(), name) {
        let _ = writeln!(hint, "To keep that field too: --keep {names}");
    }
    let label = Some(name).filter(|n| valid_name(n)).unwrap_or("NAME");
    let _ = write!(
        hint,
        "Separate field names with commas. To label input that has no saved filter: --source {label}"
    );
    Err(format!(
        "The word after the options names no saved filter, so nothing was filtered.\n{hint}"
    ))
}

/// This list of names with one more, quoted for a shell.
fn joined(list: Option<&Vec<String>>, name: &str) -> Option<String> {
    let names = [list?.as_slice(), &[name.to_owned()]].concat().join(",");
    let plain = names.len() <= 1000 && !names.contains(engine::unsafe_char);
    plain.then(|| engine::shell(&names))
}

/// Say how to write each of the two things that this word can mean.
fn both(opts: &Cli, name: &str) -> String {
    let lists = [
        ("--keep", &opts.keep),
        ("--exclude", &opts.exclude),
        ("--retain", &opts.retain),
    ];
    let listed = lists
        .into_iter()
        .find_map(|(flag, list)| Some((flag, joined(list.as_ref(), name)?)));
    let fields = match listed {
        Some((flag, names)) => format!("{flag} {names} for both fields"),
        None => format!("--keep {name} for the field"),
    };
    format!(
        "\"{name}\" names both a field and a saved filter. Use {fields}, or {} for the saved filter.",
        profiles::command(opts, Some(name))
    )
}

/// How to read a file that was named in place of a filter. Only whether it is
/// there matters, so nothing is read.
fn is_file(opts: &Cli, name: &str) -> Option<String> {
    let path = Path::new(name);
    if !path.is_file() {
        return None;
    }
    let shown = Some(name).filter(|n| n.len() <= 200 && !n.contains(engine::unsafe_char));
    let path = shown.map_or(Path::new("FILE"), Path::new);
    Some(format!(
        "{NO_FILTER}{}, but that file exists.\nTry: lyot try {} or {}",
        shown.map_or_else(|| " has that name".into(), |n| format!(" \"{n}\"")),
        engine::shell(&path.to_string_lossy()),
        reading(&profiles::command(opts, None), path)
    ))
}

const NO_FILTER: &str = "No saved filter";

/// A mistyped filter name must never print the whole input. Naming the fields
/// in the same command, or using --source, says that no saved filter is meant.
fn check_name(
    opts: &Cli,
    db: Option<&Store>,
    resolution: &Resolution,
    positional_file: bool,
) -> Result<(), String> {
    let saved = resolution.version.is_some() || resolution.guard.is_some();
    let typed = opts.rules.is_some()
        || opts.rows.is_some()
        || opts.keep.is_some()
        || opts.exclude.is_some();
    // A filter to be saved is a new one, so it is not one that is missing.
    let typed = typed || (opts.save.is_some() && (opts.name.is_none() || positional_file));
    let name = (!positional_file).then_some(opts.name.as_ref()).flatten();
    let wanted = name.or(opts.source.as_ref());
    let Some(wanted) = wanted.filter(|_| !saved && !typed) else {
        return Ok(());
    };
    let names = db.map(Store::names).transpose()?.unwrap_or_default();
    let near = engine::nearest(wanted, names.iter());
    if name.is_none() {
        if let Some(name) = near {
            let _ = writeln!(
                io::stderr().lock(),
                "Note: No filter is saved for this source, so nothing is left out. Did you mean {name}?"
            );
        }
        return Ok(());
    }
    let commands = args::commands();
    let first = if db.is_none() {
        "--stateless skips saved filters, so this name would leave nothing out.".to_owned()
    } else if let Some(name) = near {
        format!("Saved filter not found. Did you mean {name}?")
    } else if let Some(name) = engine::nearest(wanted, commands.iter()) {
        format!("Saved filter not found. Did you mean the command lyot {name}?")
    } else if names.is_empty() {
        "Saved filter not found. This workspace has none yet.".into()
    } else {
        "Saved filter not found. Check lyot profile list.".into()
    };
    Err(format!(
        "{first}\nChoose fields with --keep, or use --source NAME to label input that has no filter."
    ))
}

/// Save the filter that just worked, exactly as it ran, unless its name already
/// holds the same one.
fn save(db: &Store, name: &str, p: &Profile, before: i64) -> Result<Kept, String> {
    let agent = agent_label(None)?;
    let why = agent.as_ref().map(|_| "Saved with --save");
    let note = store::agent_note(agent.as_deref(), why)?;
    let same = db.profile(name)?;
    let same = same.filter(|n| n.version == before && n.profile == *p);
    let version = match &same {
        Some(n) => n.version,
        None => db.save_with(name, p, Some(before), note)?.version,
    };
    Ok(Kept {
        source: name.to_owned(),
        version,
        changed: same.is_none(),
        note: schema::unmatched(db, name)?,
    })
}

/// What --save did.
#[derive(Serialize)]
struct Kept {
    source: String,
    version: i64,
    changed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}

impl Kept {
    /// The filter by its new name, on another file.
    fn next(&self, opts: &Cli) -> String {
        let place = opts.workspace.as_ref().map(|w| format!(" --workspace {w}"));
        let command = format!("lyot {}{}", self.source, place.unwrap_or_default());
        reading(&command, Path::new("FILE"))
    }
    fn receipt(&self, opts: &Cli) -> String {
        let (name, version) = (&self.source, self.version);
        let mut text = if self.changed {
            format!("Saved {name} as version {version}.")
        } else {
            format!("{name} is already saved like this, as version {version}.")
        };
        let _ = write!(text, " Next time: {}", self.next(opts));
        if self.changed && version > 1 {
            let _ = write!(
                text,
                "\nIt replaced version {}. To go back: lyot undo {name}",
                version - 1
            );
        }
        if let Some(note) = &self.note {
            let _ = write!(text, "\nNote: {note}");
        }
        text
    }
}

/// Everything about --save that can be wrong before the input is read, and the
/// version that the name holds now.
fn check_save(db: &Store, name: &str, p: &Profile) -> Result<i64, String> {
    if *p == Profile::default() {
        return Err(
            "There is nothing to save yet. Choose fields with --keep, or a list with --rows."
                .into(),
        );
    }
    agent_label(None)?;
    Ok(db.profile(name)?.map_or(0, |n| n.version))
}

fn filter(
    opts: &Cli,
    db: Option<&Store>,
    resolution: &Resolution,
    read: Option<String>,
    file_path: Option<&Path>,
    ran: bool,
) -> Result<String, String> {
    let source = &resolution.matched.key;
    if resolution.blocked() {
        return Err(BLOCKED.into());
    }
    let profile = &resolution.profile;
    let saving = match (db, opts.save.as_deref()) {
        (Some(db), Some(name)) => Some((db, name, check_save(db, name, profile)?)),
        _ => None,
    };
    let input = match read {
        Some(input) => input,
        None => read_input().map_err(|e| {
            let unsaved = resolution.version.is_none() && e.starts_with(NO_INPUT);
            let name = opts.name.as_deref().filter(|_| unsaved);
            name.and_then(|n| is_file(opts, n)).unwrap_or(e)
        })?,
    };
    let hint = opts
        .input
        .or_else(|| file_path.and_then(engine::InputFormat::from_extension))
        .unwrap_or(profile.input_format);
    let data = document(&input, profile.mixed)?;
    // Only history, --stats and --json show how large the input was.
    let render = if db.is_some() || opts.stats || opts.json {
        engine::guarded_as
    } else {
        engine::guarded_unmeasured_as
    };
    let mut out = render(
        data,
        profile,
        resolution.guard.as_ref().map(|g| &g.shape),
        hint,
    )
    .map_err(|e| {
        let mut text = explain_drift_as(data, profile, e, source, hint);
        if text.contains('\n') && resolution.version.is_some() {
            let _ = write!(
                text,
                "\nThis filter is saved. See it with lyot profile show {source}."
            );
        }
        if text.contains('\n') && ran {
            text.push_str("\nThe command already ran. Check what it changed before you repeat it.");
        }
        text
    })?;
    if data.len() != input.len() && out.input_tokens != 0 {
        out.input_tokens = engine::tokens(&input, &profile.tokenizer)?;
    }
    if resolution.guard.is_none()
        && resolution.inferred()
        && resolution.version.is_some()
        && risky_omission(&out)
    {
        return Err("Inferred rule hides a warning, error or pagination field. The command ran. Check the original data before choosing an explicit source.".into());
    }
    let entry = db
        .map(|db| {
            db.record_checked(
                source,
                &input,
                &out,
                profile,
                opts.cache_hours,
                resolution.stamp,
            )
        })
        .transpose()?;
    let kept = saving.map(|(db, name, before)| {
        let mut saved = profile.clone();
        saved.input_format = if hint == engine::InputFormat::Auto {
            engine::InputFormat::from_label(out.input_format).unwrap_or(hint)
        } else {
            hint
        };
        save(db, name, &saved, before)
    });
    let kept = kept.transpose()?;
    if let Some(kept) = kept.as_ref().filter(|_| !opts.json) {
        let _ = writeln!(io::stderr().lock(), "{}", kept.receipt(opts));
    }
    view(opts, source, out, entry.as_ref(), kept.as_ref())
}
fn history(opts: &Cli, entries: &[Entry]) -> Result<String, String> {
    if opts.json {
        return encoded(&entries, true);
    }
    if entries.is_empty() {
        return Ok("No matching runs in this workspace.".into());
    }
    let mut lines = vec!["RUN  SOURCE  VIEW  TOKENS IN → OUT  RAW  TIME (UNIX)".to_string()];
    for e in entries {
        lines.push(format!(
            "{}  {}  {}  {} → {}  {}  {}",
            e.id,
            e.source,
            e.format,
            e.input_tokens,
            e.output_tokens,
            if e.cached { "yes" } else { "no" },
            e.created
        ));
    }
    Ok(lines.join("\n"))
}
/// The costs of each view. The views themselves would cost a reader more than
/// the input they are meant to replace, so they have to be asked for.
fn alternatives(opts: &Cli, input: &str, p: &Profile, full: bool) -> Result<String, String> {
    if full && !opts.json {
        return Err("Use --include-text together with --json.".into());
    }
    let hint = opts.input.unwrap_or(p.input_format);
    let alternatives =
        engine::benchmark_as(input, p, hint).map_err(|e| explain_as(input, p, e, hint))?;
    if opts.json {
        let mut views = Vec::with_capacity(alternatives.len());
        for o in &alternatives {
            let mut view = if full {
                json!(o)
            } else {
                json!({"format":o.format,"input_tokens":o.input_tokens,
                    "output_tokens":o.output_tokens,"notes":o.notes})
            };
            view["omitted_count"] = json!(o.omitted.len());
            views.push(view);
        }
        return encoded(&views, true);
    }
    let mut lines = vec![format!(
        "VIEW      INPUT    OUTPUT    TOKENIZER ({})",
        p.tokenizer
    )];
    for o in alternatives {
        lines.push(format!(
            "{:9} {:>6}  {:>8}    {} omitted paths",
            o.format,
            o.input_tokens,
            o.output_tokens,
            o.omitted.len()
        ));
    }
    Ok(lines.join("\n"))
}
fn recent(
    opts: &Cli,
    db: &Store,
    query: Option<&str>,
    limit: usize,
    since: Option<&str>,
) -> Result<String, String> {
    let mut entries = db.list(query, opts.source.as_deref(), limit)?;
    if let Some(interval) = since {
        let secs = [('s', 1), ('m', 60), ('h', 3600), ('d', 86400)]
            .into_iter()
            .find_map(|(u, n)| {
                interval
                    .strip_suffix(u)?
                    .parse::<u64>()
                    .ok()?
                    .checked_mul(n)
            })
            .filter(|n| *n > 0)
            .ok_or("Use a positive duration like 30m, 1h or 7d.")?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| "Check the system clock.")?
            .as_secs();
        entries.retain(|e| u64::try_from(e.created).is_ok_and(|t| t >= now.saturating_sub(secs)));
    }
    history(opts, &entries)
}
/// Run a program and filter what it prints. `ended` learns how it ended.
fn wrap(
    opts: &Cli,
    db: Option<&Store>,
    resolution: &Resolution,
    argv: &[std::ffi::OsString],
    (seconds, show_stderr): (u64, bool),
    ended: &mut Option<runner::Child>,
) -> Result<String, String> {
    let child = ended.insert(runner::Child::default());
    if resolution.blocked() {
        return Err(BLOCKED.into());
    }
    let input = runner::capture(argv, seconds, show_stderr, child)?;
    let mut text = filter(opts, db, resolution, Some(input), None, true)?;
    // Some programs warn there and still succeed.
    if let Some(said) = child.stderr.as_deref() {
        if opts.json {
            let mut reply: serde_json::Value =
                serde_json::from_str(&text).map_err(|_| "Unable to serialize the result.")?;
            reply["child_stderr"] = json!(said);
            text = encoded(&reply, true)?;
        } else {
            let _ = writeln!(io::stderr().lock(), "{}", quoted(said));
        }
    }
    Ok(text)
}
/// Text of another program, marked so that nobody takes it for Lyot's.
fn quoted(said: &str) -> String {
    let lines: Vec<_> = said.lines().map(|line| format!("  | {line}")).collect();
    format!(
        "The program's own stderr, last lines:\n{}",
        lines.join("\n")
    )
}
fn execute(opts: &Cli, ended: &mut Option<runner::Child>) -> Result<String, String> {
    let machine = opts.json;
    if opts.source.is_some()
        && !matches!(
            &opts.command,
            None | Some(
                Action::Run { .. }
                    | Action::Resolve { .. }
                    | Action::Benchmark { id: None, .. }
                    | Action::Search { .. }
                    | Action::History { .. }
                    | Action::Suggest
            )
        )
    {
        if matches!(&opts.command, Some(Action::Benchmark { .. })) {
            return Err(
                "--source cannot be combined with a retained run ID. The run has its own source."
                    .into(),
            );
        }
        return Err("This command does not accept --source. If it takes a source, pass the name positionally. No changes were made.".into());
    }
    if opts.save.is_some() {
        if opts.command.is_some() {
            return Err("Use --save only on a stdin filter, as in your-command | lyot --keep a,b --save NAME.".into());
        }
        if opts.stateless {
            return Err("Cannot combine --save with --stateless.".into());
        }
    }
    if opts.cache_hours.is_some()
        && !matches!(
            &opts.command,
            None | Some(
                Action::Run { .. }
                    | Action::Present { .. }
                    | Action::Init(_)
                    | Action::Hook {
                        action: hook::Command::Install(_)
                    }
            )
        )
    {
        return Err(
            "Use --cache-hours only on a filter, run, present, init, or hook install.".into(),
        );
    }
    let overriding = opts.selects()
        || opts.format.is_some()
        || opts.rules.is_some()
        || opts.tokenizer.is_some()
        || opts.max_tokens.is_some();
    let measuring = matches!(&opts.command, Some(Action::Try { .. }));
    if opts.mixed
        && !matches!(
            opts.command,
            None | Some(Action::Run { .. } | Action::Try { .. })
        )
    {
        return Err("Use --mixed on a filter, run or try.".into());
    }
    let more = opts.keep.is_some()
        || opts.exclude.is_some()
        || opts.retain.is_some()
        || opts.wheres.is_some()
        || opts.queries()
        || opts.max_tokens.is_some()
        || opts.format.is_some()
        || opts.rules.is_some()
        || opts.tokenizer.is_some();
    if measuring && more {
        return Err("lyot try measures every field, so --rows is the only view option it takes. Use the others on the filter it suggests.".into());
    }
    if overriding
        && !measuring
        && !matches!(
            &opts.command,
            None | Some(
                Action::Run { .. }
                    | Action::Resolve { .. }
                    | Action::Demo
                    | Action::Benchmark { .. }
                    | Action::Replay {
                        original: false,
                        ..
                    }
                    | Action::Diff { other: None, .. }
                    | Action::Profile {
                        action: Edit::Update(_)
                    }
            )
        )
    {
        return Err("View options are not valid for this command. No changes were made. Use lyot profile update SOURCE to save rules or try them on stdin.".into());
    }
    if opts.input.is_some()
        && !matches!(
            &opts.command,
            None | Some(
                Action::Try { .. }
                    | Action::Run { .. }
                    | Action::Benchmark { .. }
                    | Action::Replay {
                        original: false,
                        ..
                    }
                    | Action::Diff { other: None, .. }
                    | Action::Show { .. }
                    | Action::Profile {
                        action: Edit::Update(_)
                    }
                    | Action::Present { .. }
                    | Action::Schema {
                        action: schema::Command::Learn { .. }
                            | schema::Command::Diff { .. }
                            | schema::Command::Repair { .. }
                    }
            )
        )
    {
        return Err("Use --input only with commands that parse input data.".into());
    }
    let workspace = lyot::compat::workspace(opts.workspace.clone())?;
    if !valid_name(&workspace) {
        return Err("Invalid workspace. Choose 1 to 96 letters, digits, dots, underscores or hyphens, starting with a letter or digit.".into());
    }
    if opts.cache_hours.is_some_and(|h| h > 720) || (opts.stateless && opts.cache_hours.is_some()) {
        return Err("Choose 0 to 720 cache hours or use --stateless on its own.".into());
    }
    if opts.name.is_some() && opts.command.is_some() {
        return Err(
            "Use --source NAME with a subcommand. A positional source is only for stdin filtering."
                .into(),
        );
    }
    let file_arg =
        opts.command.is_none() && opts.name.as_deref().is_some_and(|n| Path::new(n).is_file());
    if opts.name.is_some() && opts.source.is_some() && !file_arg {
        return Err("Name the source once, either as a positional name or --source.".into());
    }
    if opts.stateless
        && !matches!(
            &opts.command,
            None | Some(
                Action::Run { .. }
                    | Action::Resolve { .. }
                    | Action::Benchmark { id: None, .. }
                    | Action::Demo
                    | Action::Hello { .. }
                    | Action::Try { .. }
                    | Action::Doctor { .. }
                    | Action::Skill { .. }
            )
        )
    {
        return Err(
            "Stateless mode supports only filters, run, resolve, demo, hello, try, doctor, skill and stdin benchmarks."
                .into(),
        );
    }
    match &opts.command {
        Some(Action::Hook { action }) => {
            return hook::execute(action, opts.cache_hours, machine);
        }
        Some(Action::Init(_) | Action::Doctor { hook: true }) => {
            return Err("This command does not take options of a filter. Check its --help.".into());
        }
        Some(Action::Wrap { .. }) => {
            return Err(
                "Supply a program and its arguments after --, as in lyot wrap -- gh api x.".into(),
            );
        }
        Some(Action::Skill {
            action: Some(action),
            full,
        }) => {
            if *full {
                return Err("Use --full on its own, as in lyot skill --full.".into());
            }
            return skill_install::execute(action, GUIDE, machine);
        }
        Some(Action::Skill { action: None, full }) => {
            let guide = if *full {
                include_str!("../docs/agent-reference.md")
            } else {
                GUIDE
            };
            return if machine {
                encoded(&json!({"skill":guide}), true)
            } else {
                Ok(guide.into())
            };
        }
        Some(Action::Demo) if !(machine || opts.stats || overriding) => {
            return terminal::demo(terminal::attached() && terminal::styled());
        }
        Some(Action::Demo) => {
            let inbox = engine::render(INBOX, &profiles::apply(opts, Profile::default())?)?;
            if machine && !opts.stats && !overriding {
                // The same report as without --json. Scripts read the inbox from output.
                let (command, report) = terminal::report()?;
                return encoded(
                    &json!({"source":"demo","entry":null,"sample":"inbox","output":inbox,"report":{
                        "sample":"build-report","command":command,"format":report.format,
                        "input_tokens":report.input_tokens,"output_tokens":report.output_tokens,"text":report.text}}),
                    true,
                );
            }
            if !machine {
                let _ = writeln!(io::stderr().lock(), "SAMPLE · inbox");
            }
            return view(opts, "demo", inbox, None, None);
        }
        Some(Action::Discover(scan)) => return scan.run(machine),
        Some(Action::Hello {
            installed_at,
            save,
            force,
        }) => {
            // Empty when a person gets the card itself, which main then plays.
            return hello::text(
                *installed_at,
                save.as_ref().map(|p| p.as_deref()),
                *force,
                machine,
            );
        }
        Some(Action::Setup) => {
            return hello::setup_text(machine);
        }
        Some(Action::Try { file }) => {
            // A bare - means stdin, as in other tools. A file with that name is ./-
            let file = file.as_deref().filter(|path| path.as_os_str() != "-");
            let rows = opts.rows.as_deref();
            rows.map_or(Ok(()), profiles::check_rows)?;
            let input = match file {
                Some(path) => read_file(path)?,
                None if io::stdin().is_terminal() => {
                    return Err(
                        "Name a JSON file, or pipe JSON in: your-command | lyot try.".into(),
                    );
                }
                None => read_input()?,
            };
            let hint = input_hint(opts, file);
            let mut costs = engine::costs_as(document(&input, opts.mixed)?, rows, hint)?;
            if let Some(filter) = &mut costs.suggestion
                && (opts.stateless || !Store::untouched(&workspace, "stdin"))
            {
                filter.without_state();
            }
            if let (Some(path), Some(filter)) = (file, &mut costs.suggestion) {
                filter.command = reading(&filter.command, path);
            }
            return if machine {
                encoded(&costs, true)
            } else {
                let person = terminal::attached();
                terminal::costs(&costs, file.is_some(), person, person && terminal::styled())
            };
        }
        Some(Action::Doctor { .. }) => {
            let o = engine::render(INBOX, &Profile::default())?;
            if !o.text.contains("The build passed on Linux.")
                || !o.text.contains("Check the docs before merging.")
                || !o.text.contains("[1 more message]")
            {
                return Err("Engine check failed. Rebuild from a trusted checkout.".into());
            }
            return encoded(
                &json!({"ok":true,"version":env!("CARGO_PKG_VERSION"),"input_limit":engine::INPUT_LIMIT,"role":"client","engine":o.format}),
                machine,
            );
        }
        Some(Action::Update { check }) => {
            let done = update::run(*check, terminal::attached() && !machine)?;
            return if machine {
                encoded(&done, true)
            } else {
                Ok(update::describe(&done))
            };
        }
        _ => (),
    }
    let db = if opts.stateless {
        None
    } else {
        Some(Store::open(&workspace)?)
    };
    let command = match &opts.command {
        None => {
            if let (Some(db), Some(name)) = (&db, &opts.save) {
                if !valid_name(name) {
                    return Err(BAD_NAME.into());
                }
                profiles::check_new(db, name)?;
            }
            let pos = check_positional(opts, db.as_ref())?;
            let (read, file_path) = match pos {
                Positional::None => (None, None),
                Positional::Stdin(s) => (Some(s), None),
                Positional::File(s, p) => (Some(s), Some(p)),
            };
            let is_file_arg = file_path.is_some();
            let resolution = Resolution::new(opts, db.as_ref(), &[], is_file_arg)?;
            check_name(opts, db.as_ref(), &resolution, is_file_arg)?;
            return filter(
                opts,
                db.as_ref(),
                &resolution,
                read,
                file_path.as_deref(),
                false,
            );
        }
        Some(Action::Resolve { argv }) => {
            return Resolution::new(opts, db.as_ref(), argv, false)?.explain(
                opts,
                db.as_ref(),
                &workspace,
            );
        }
        Some(Action::Run {
            show_stderr,
            timeout,
            argv,
        }) => {
            let resolution = Resolution::new(opts, db.as_ref(), argv, false)?;
            check_name(opts, db.as_ref(), &resolution, false)?;
            let how = (*timeout, *show_stderr);
            return wrap(opts, db.as_ref(), &resolution, argv, how, ended);
        }
        Some(Action::Benchmark {
            id: None,
            include_text,
        }) => {
            let resolution = Resolution::new(opts, db.as_ref(), &[], false)?;
            if resolution.blocked() {
                return Err("Name the saved view with --source before benchmarking.".into());
            }
            return alternatives(
                opts,
                document(&read_input()?, resolution.profile.mixed)?,
                &resolution.profile,
                *include_text,
            );
        }
        Some(cmd) => cmd,
    };
    let db = db.as_ref().ok_or("Command requires local storage.")?;
    match command {
        Action::Present {source, introduce} => agent::present(opts,db,source,*introduce),
        Action::More {id} => agent::more(db,id.as_deref(),machine),
        Action::Schema{ action }=>schema::execute(db,action,opts.input,machine),
        Action::History { limit, since } => recent(opts, db, None, *limit, since.as_deref()),
        Action::Search {
            query,
            limit,
            since,
        } => recent(opts, db, Some(query), *limit, since.as_deref()),
        Action::Show { id, pointer, field } => {
            let field = pointer.as_deref().or(field.as_deref()).unwrap_or_default();
            if field.is_empty() {
                return Err(
                    "Choose a nonempty field pointer or use raw for the entire document.".into(),
                );
            }
            let saved = db.get(id, false)?;
            let value = engine::extract_as(document(&saved.input, saved.profile.mixed)?, field, opts.input.unwrap_or_else(|| saved.parser()))?;
            let tokens = engine::tokens(&value, &saved.profile.tokenizer)?;
            db.lookup(id, field)?;
            db.record_recovery(&saved.entry.source, tokens)?;
            Ok(value)
        }
        Action::Suggest => {
            let rows = profiles::suggestions(db, opts.source.as_deref())?;
            if machine {
                return encoded(&rows, true);
            }
            if rows.is_empty() {
                return Ok("No repeated field lookups in retained runs.".into());
            }
            Ok(rows
                .into_iter()
                .map(|r| {
                    format!(
                        "{} · {} reads · consider keeping {} in future results",
                        r.source, r.reads, r.field
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"))
        }
        Action::Delete { id } => {
            db.delete(id)?;
            encoded(&json!({"deleted":id}), machine)
        }
        Action::Clear { yes } => {
            if !yes {
                return Err(
                    "This deletes all runs in this workspace. Pass --yes to confirm.".into(),
                );
            }
            db.clear()?;
            encoded(&json!({"cleared":true}), machine)
        }
        Action::Usage(o) => o.local(db,&workspace,machine),
        Action::ResetUsage { yes } => usage::reset(db, *yes, machine),
        Action::Stats(options) => options.local(db, machine),
        Action::Sources => {
            let mut map = BTreeMap::<String, (usize, usize, usize, usize)>::new();
            for e in db.list(None, None, 500)? {
                let s = map.entry(e.source).or_default();
                s.0 += 1;
                s.1 += e.input_tokens;
                s.2 += e.output_tokens;
                s.3 += e.reads;
            }
            let rows=map.iter().map(|(s,(runs,input,output,reads))|json!({"source":s,"runs":runs,"input_tokens":input,"output_tokens":output,"reads":reads,"recommendation":if *reads>=3{"Review repeatedly retrieved fields before changing the profile."}else if output>input{"Compare alternative formats."}else{"No change suggested."}})).collect::<Vec<_>>();
            encoded(&rows, machine)
        }
        Action::Settings {
            retention_hours,
            max_entries,
            yes,
        } => {
            let old = db.settings()?;
            if retention_hours.is_none() && max_entries.is_none() {
                return encoded(&old, machine);
            }
            let hours = retention_hours.unwrap_or(old.retention_hours);
            let limit = max_entries.unwrap_or(old.max_entries);
            Store::check_limits(*retention_hours, limit)?;
            if !yes
                && (hours < old.retention_hours
                    || limit < old.max_entries
                    || (retention_hours == &Some(0) && db.stats()?.cached > 0))
            {
                return Err("Lower limits may delete retained data. Pass --yes to confirm.".into());
            }
            if retention_hours.is_none() {
                return encoded(&db.resize_history(limit)?, machine);
            }
            encoded(&db.configure(hours, limit)?, machine)
        }
        Action::Raw { id } => {
            let s = db.get(id, true)?;
            // A hook run counts from what the agent would have read, which can be a part.
            let tokens = if s.entry.format == "hook" {
                engine::tokens(&s.input, &s.profile.tokenizer)?
            } else {
                s.entry.input_tokens
            };
            db.record_recovery(&s.entry.source, tokens)?;
            if machine {
                encoded(&json!({"entry":s.entry,"input":s.input}), true)
            } else {
                Ok(s.input)
            }
        }
        Action::Inspect { id } => {
            let s = db.get(id, false)?;
            encoded(
                &json!({"entry":s.entry,"fields":s.output.fields,"omitted":s.output.omitted,"notes":s.output.notes,"profile":s.profile}),
                machine,
            )
        }
        Action::Replay { id, original, .. } => {
            let s = db.get(id, false)?;
            let data = document(&s.input, s.profile.mixed)?;
            if *original {
                db.record_recovery(&s.entry.source, s.output.output_tokens)?;
                return view(opts, &s.entry.source, s.output, None, None);
            }
            let hint = opts.input.unwrap_or_else(|| s.parser());
            let snap=db.snapshot(&s.entry.source)?;
            let p=profiles::apply(opts,snap.profile.map(|n|n.profile).unwrap_or_default())?;
            let out=engine::guarded_as(data,&p,snap.guard.as_ref().map(|g|&g.shape),hint)
                .map_err(|e|explain_drift_as(data,&p,e,&s.entry.source,hint))?;
            db.record_recovery(&s.entry.source, out.output_tokens)?;
            view(opts, &s.entry.source,out, None, None)
        }
        Action::Diff { id, other } => {
            let first = db.get(id, false)?;
            let second = if let Some(next) = other {
                db.get(next, false)?.output
            } else {
                let p = profiles::apply(opts, profiles::current(Some(db), &first.entry.source)?)?;
                engine::guarded_as(document(&first.input, first.profile.mixed)?, &p, None, opts.input.unwrap_or_else(|| first.parser()))?
            };
            if machine {
                encoded(&json!({"before":first.output,"after":second}), true)
            } else {
                Ok(format!(
                    "Before ({} tokens)\n{}\n\nAfter ({} tokens)\n{}",
                    first.output.output_tokens,
                    first.output.text,
                    second.output_tokens,
                    second.text
                ))
            }
        }
        Action::Benchmark { id: Some(id), include_text } => {
            let s = db.get(id, false)?;
            let mut p = profiles::apply(opts, profiles::current(Some(db), &s.entry.source)?)?;
            p.input_format = s.parser();
            alternatives(opts, document(&s.input, s.profile.mixed)?, &p, *include_text)
        }
        Action::Profile {action:Edit::Changes{source}}=>encoded(&db.latest_changes(source)?,machine),
        Action::Profile {
            action: Edit::List { query, offset, limit },
        } => {
            let list = db.profile_page(query, *offset, *limit)?;
            if !machine && terminal::attached() {
                Ok(profiles::list_table(&list))
            } else {
                encoded(&list, machine)
            }
        }
        Action::Profile {
            action: Edit::Show { source },
        } => encoded(
            &db.profile(source)?
                .ok_or("Profile not found. Check lyot profile list or create one with lyot profile update SOURCE --keep FIELD.")?,
            machine,
        ),
        Action::Profile {
            action: Edit::Export { source },
        } => encoded(
            &db.profile(source)?.ok_or("Profile not found. Check lyot profile list in this workspace.")?.profile,
            machine,
        ),
        Action::Profile {
            action: Edit::Versions { source },
        } => {
            let list = db.versions(source)?;
            if machine {
                encoded(&list, true)
            } else if list.is_empty() {
                Err("Profile not found. Check lyot profile list in this workspace.".into())
            } else {
                Ok(profiles::versions(&list))
            }
        }
        _ => {
            let done = profiles::edit(db, opts, command)?;
            let undone = match command {
                Action::Undo { source, .. }
                | Action::Profile {
                    action: Edit::Undo { source, .. },
                } => schema::unmatched(db, source)?,
                _ => None,
            };
            if machine {
                let mut reply = json!(done);
                if let Some(note) = undone {
                    reply["note"] = json!(note);
                }
                encoded(&reply, true)
            } else {
                if let Some(note) = undone {
                    let _ = writeln!(io::stderr().lock(), "Note: {note}");
                }
                Ok(profiles::saved(&done))
            }
        }
    }
}
fn report(message: &str, machine: bool, hint: Option<&str>) -> ExitCode {
    fail(message, machine, hint, None)
}
fn fail(
    message: &str,
    machine: bool,
    hint: Option<&str>,
    child: Option<&runner::Child>,
) -> ExitCode {
    let lower = message.to_ascii_lowercase();
    // These repeat a name that was typed or read, which must not decide the code.
    let quoting = message.starts_with('"')
        || message.starts_with("Unknown option")
        || message.starts_with(engine::HIDES);
    let (code, exit) = if quoting {
        ("E_INVALID", 2)
    } else if message.starts_with("YAML expansion is too complex") {
        ("E_LIMIT", 2)
    } else if lower.starts_with("schema drift detected") {
        ("E_DRIFT", 2)
    } else if lower.starts_with("update failed") {
        ("E_UPDATE", 1)
    } else if message.starts_with(NO_FILTER)
        || lower.contains("not found")
        || lower.contains("not cached")
    {
        ("E_ABSENT", 4)
    } else if lower.contains("conflict") || lower.contains("busy") {
        ("E_CONFLICT", 5)
    } else if lower.starts_with("command ")
        || lower.contains("storage")
        || lower.contains("database")
        || lower.contains("listen")
    {
        ("E_RUNTIME", 1)
    } else {
        ("E_INVALID", 2)
    };
    let mut err = io::stderr().lock();
    if machine {
        let hint = hint.unwrap_or(
            "Check lyot --help. If a command already ran, verify its state before retrying.",
        );
        let mut error = json!({"code":code,"message":message,"hint":hint});
        if let Some(child) = child {
            error["child_exit"] = json!(child.exit);
            if let Some(said) = &child.stderr {
                error["child_stderr"] = json!(said);
            }
        }
        let _ = writeln!(err, "{}", json!({"error":error}));
    } else {
        let _ = writeln!(err, "{code}  {message}");
        if let Some(said) = child.and_then(|c| c.stderr.as_ref()) {
            let _ = writeln!(err, "{}", quoted(said));
        }
        if let Some(hint) = hint {
            let _ = writeln!(err, "{hint}");
        }
    }
    ExitCode::from(exit)
}
/// A text, and whether all of it went well.
type Answer = Result<(String, bool), String>;
/// `lyot init` and `lyot doctor --hook` print what they found even if a part of it failed.
fn agents(opts: &Cli) -> Option<Answer> {
    use harnesses::{doctor, env::Env, init};
    let work: Box<dyn Fn(&Env) -> Answer> = match &opts.command {
        Some(Action::Init(args)) => {
            Box::new(|env| init::execute(args, env, opts.cache_hours, opts.json))
        }
        Some(Action::Doctor { hook: true }) => Box::new(|env| doctor::execute(env, opts.json)),
        _ => return None,
    };
    // `execute` says which options do not go with these.
    let others = opts.selects()
        || opts.mixed
        || opts.stateless
        || opts.save.is_some()
        || opts.source.is_some()
        || opts.name.is_some()
        || opts.format.is_some()
        || opts.input.is_some()
        || opts.rules.is_some()
        || opts.tokenizer.is_some()
        || opts.max_tokens.is_some();
    if others || opts.cache_hours.is_some_and(|h| h > 720) {
        return None;
    }
    Some(Env::real().and_then(|env| work(&env)))
}
/// Route shortcuts before validation, so the underlying output contracts,
/// incompatible options and exact raw byte handling stay identical.
fn shortcuts(opts: &mut Cli) -> Result<(), String> {
    opts.command = match opts.command.take() {
        Some(Action::Replay { id, raw: true, .. }) => Some(Action::Raw { id }),
        Some(Action::Replay { id, info: true, .. }) => Some(Action::Inspect { id }),
        Some(Action::Replay {
            id,
            path: Some(pointer),
            ..
        }) => Some(Action::Show {
            id,
            pointer: Some(pointer),
            field: None,
        }),
        Some(Action::Profile {
            action: Edit::Apply { source },
        }) => {
            if opts.name.is_some()
                || opts.stateless
                || opts.rules.is_some()
                || opts.source.is_some()
            {
                return Err("Use lyot profile apply NAME with stdin and a stored profile.".into());
            }
            let workspace = lyot::compat::workspace(opts.workspace.clone())?;
            if Store::open(&workspace)?.profile(&source)?.is_none() {
                return Err("Profile not found. Check lyot profile list.".into());
            }
            opts.name = Some(source);
            None
        }
        Some(command) => match saved_name(&command, opts)? {
            Some(old) => {
                let _ = writeln!(
                    io::stderr().lock(),
                    "Note: lyot {old} is a command of its own now. This used your saved filter called {old}. To keep doing that, write lyot profile apply {old}."
                );
                opts.name = Some(old.into());
                None
            }
            None => Some(command),
        },
        None => None,
    };
    Ok(())
}
/// `init`, `wrap` and `discover` were free names for a saved filter until 0.3.0. If somebody has one
/// and pipes data in, the name still means that filter.
fn saved_name(command: &Action, opts: &Cli) -> Result<Option<&'static str>, String> {
    let workspace = || lyot::compat::workspace(opts.workspace.clone());
    let old = match command {
        Action::Init(args) if args.bare() => "init",
        Action::Wrap { argv, .. } if argv.is_empty() => "wrap",
        // A scan promises to leave the workspace as it is, so this may not even open it to write.
        Action::Discover(scan) => {
            let known =
                scan.bare() && piped() && Store::has_profile_readonly(&workspace()?, "discover")?;
            return Ok(known.then_some("discover"));
        }
        _ => return Ok(None),
    };
    let known = || workspace().is_ok_and(|workspace| !Store::untouched(&workspace, old));
    Ok((piped() && known()).then_some(old))
}
/// Whether somebody sends data, and not only no terminal.
fn piped() -> bool {
    #[cfg(unix)]
    {
        use rustix::fs::{FileType, fstat};
        fstat(io::stdin()).is_ok_and(|stat| {
            matches!(
                FileType::from_raw_mode(stat.st_mode),
                FileType::Fifo | FileType::RegularFile | FileType::Socket
            )
        })
    }
    #[cfg(not(unix))]
    !io::stdin().is_terminal()
}
fn main() -> ExitCode {
    let mut argv = env::args_os().collect::<Vec<_>>();
    // Nothing may fail before this.
    if let Some(code) = hook::intercept(&argv) {
        return code;
    }
    if (argv.len() == 1 && io::stdin().is_terminal()) || (argv.len() == 2 && argv[1] == "hook") {
        argv.push("--help".into());
    }
    if argv.len() == 3 && argv[1] == "help" && argv[2] == "--all" {
        let _ = io::stdout().lock().write_all(args::reference().as_bytes());
        return ExitCode::SUCCESS;
    }
    match args::spelled_out(&mut argv) {
        Ok(()) => (),
        Err(hint) => return report("Unknown command.", false, Some(&hint)),
    }
    let mut opts = match args::parse(argv.clone()) {
        Ok(o) => o,
        Err(e) if matches!(e.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion) => {
            let _ = e.print();
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            let (message, hint) = args::usage_error(&e, &argv);
            let machine = env::args_os()
                .skip(1)
                .take_while(|v| v != "--")
                .any(|v| v == "--json");
            return report(&message, machine, hint.as_deref());
        }
    };
    if let Err(e) = shortcuts(&mut opts) {
        return report(&e, opts.json, None);
    }
    let mut child = None;
    if let Some(done) = agents(&opts) {
        return match done {
            Ok((text, ok)) => {
                let _ = writeln!(io::stdout().lock(), "{text}");
                if ok {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::FAILURE
                }
            }
            Err(e) => report(&e, opts.json, None),
        };
    }
    let mut text = match execute(&opts, &mut child) {
        Ok(s) => s,
        Err(e) => {
            let child = child.as_ref();
            let hint = match &opts.command {
                _ if e.starts_with("Schema drift detected") => Some(DRIFTED),
                Some(Action::Try { .. }) if e.starts_with("Invalid JSON") => Some(
                    "Some tools print JSON only with a flag, such as --json or -o json. Check for extra text around it.",
                ),
                Some(Action::Try { .. }) if e.starts_with("Input exceeds") => Some(
                    "Ask for fewer records if the command has a limit, such as --limit 20 or per_page=20.",
                ),
                Some(Action::Run { .. }) if e.starts_with("Ambiguous saved rule") => Some(
                    "Check lyot resolve -- PROGRAM ARGS. Use lyot run --source NAME -- PROGRAM ARGS.",
                ),
                Some(Action::Run { .. }) if e.starts_with("lyot run takes") => None,
                Some(Action::Run { .. }) => Some(
                    "Check upstream state before repeating a command. Use a saved input for recovery.",
                ),
                Some(Action::Profile { .. }) if e.contains("conflict") => Some(
                    "Check lyot profile show SOURCE and reconcile your edits before changing --expected.",
                ),
                _ if e.starts_with("Rendered view exceeds") => {
                    Some("lyot try shows what each field costs, whatever the size.")
                }
                _ => None,
            };
            // Guidance quotes the input, so never classify the failure by it.
            return match e.split_once('\n') {
                Some((message, guide)) => fail(message, opts.json, Some(guide), child),
                None => fail(&e, opts.json, hint, child),
            };
        }
    };
    if let Some(Action::Hello { installed_at, .. }) = opts.command
        && text.is_empty()
    {
        return hello::play(installed_at).map_or_else(
            |_| report("Unable to show the card. Try lyot demo.", false, None),
            ExitCode::from,
        );
    }
    if matches!(opts.command, Some(Action::Setup)) && text.is_empty() {
        return hello::play_setup().map_or_else(
            |_| report("Unable to open setup. Try lyot hook install.", false, None),
            ExitCode::from,
        );
    }
    if !text.ends_with('\n')
        && !matches!(
            opts.command,
            Some(Action::Raw { .. } | Action::Present { .. })
        )
    {
        text.push('\n');
    }
    let mut out = io::stdout().lock();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(_) => report(
            "Unable to write the complete result. Discard partial output.",
            opts.json,
            None,
        ),
    }
}
