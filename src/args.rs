use clap::{
    Arg, Args, Command, CommandFactory, FromArgMatches, Parser, Subcommand,
    builder::{PossibleValue, PossibleValuesParser, TypedValueParser},
    error::{ContextKind, ErrorKind},
};
use std::{ffi::OsString, path::PathBuf};

/// People and agents guess json, so it is another name for compact. Only
/// compact is ever saved, because older clients refuse a profile with json.
fn canonical(format: String) -> String {
    if format == "json" {
        "compact".into()
    } else {
        format
    }
}

fn formats() -> impl TypedValueParser<Value = String> {
    PossibleValuesParser::new([
        PossibleValue::new("auto"),
        PossibleValue::new("compact").alias("json"),
        PossibleValue::new("chat").hide(true),
        PossibleValue::new("table"),
        PossibleValue::new("lines"),
    ])
    .map(canonical)
}

fn input_formats() -> impl TypedValueParser<Value = lyot::engine::InputFormat> {
    PossibleValuesParser::new([
        PossibleValue::new("auto"),
        PossibleValue::new("json"),
        PossibleValue::new("jsonl").alias("ndjson"),
        PossibleValue::new("yaml").alias("yml"),
        PossibleValue::new("yaml-stream"),
        PossibleValue::new("xml"),
        PossibleValue::new("toml"),
        PossibleValue::new("csv"),
        PossibleValue::new("tsv"),
    ])
    .map(|name: String| lyot::engine::InputFormat::parse_name(&name).unwrap_or_default())
}

const ROOT_HELP: &str = "\
Lyot filters large tool results locally before your coding agent reads them.
Usage: lyot [OPTIONS] [SOURCE|FILE]   or   lyot COMMAND [ARGS]

Get Started:
  setup          Review your settings and choose which agents to connect
  discover       Find costly tool results in past sessions
  try FILE       See what each field costs in tokens
  demo           Try a sample build report
  Filter a pipe  your-command | lyot --keep id,status --stats

Manage:
  init           Connect agents or check hooks with lyot init --status
  stats          See how many tokens you saved
  replay ID      Read a saved result again
  update         Check for and install a signed release

Use lyot help --all for all commands or lyot COMMAND --help for options.";

#[derive(Debug, Parser)]
#[command(
    version,
    bin_name = "lyot",
    color = clap::ColorChoice::Never,
    disable_help_subcommand = true,
    about = "Filter structured data locally before it reaches an agent",
    override_usage = "lyot [OPTIONS] [SOURCE|FILE]
       lyot [OPTIONS] <COMMAND> [ARGS]...",
    override_help = ROOT_HELP
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Action>,
    /// Source name or structured file (JSON, JSONL, YAML, XML, TOML, CSV, TSV) to filter. Defaults to stdin.
    #[arg(value_name = "SOURCE")]
    pub name: Option<String>,
    /// Save this filter under a name once it has worked on this input. Use it later as
    /// lyot NAME.
    #[arg(long = "save", id = "save_as", value_name = "NAME")]
    pub save: Option<String>,
    /// Whether that name follows an option that selects data, where it may be a
    /// field after a space.
    #[arg(skip)]
    pub trailing: bool,
    /// Name the input source or filter history, search or suggestions.
    #[arg(
        long = "source",
        global = true,
        id = "source_override",
        value_name = "SOURCE"
    )]
    pub source: Option<String>,
    /// Separate data and profiles. Defaults to LYOT_WORKSPACE, your setup choice, or default.
    #[arg(long, global = true)]
    pub workspace: Option<String>,
    /// Do not read or write any database.
    #[arg(long, global = true)]
    pub stateless: bool,
    /// Keep this input and its result locally for 1..720 hours, or 0 for metadata only.
    #[arg(long, global = true)]
    pub cache_hours: Option<u32>,
    /// Print machine-readable JSON. Errors go to stderr.
    #[arg(long, global = true)]
    pub json: bool,
    /// Show token counts, source and run ID on stderr.
    #[arg(long, global = true)]
    pub stats: bool,
    /// Output format. json means compact. Profile update saves view options for future runs.
    #[arg(long, global = true, value_parser = formats())]
    pub format: Option<String>,
    /// Input format. Auto-detects JSON, JSONL, YAML, XML, TOML, CSV and TSV by default.
    #[arg(long, global = true, value_name = "FORMAT", value_parser = input_formats())]
    pub input: Option<lyot::engine::InputFormat>,
    /// Tokenizer for local counts.
    #[arg(long,global=true,value_parser=["o200k_base","cl100k_base"])]
    pub tokenizer: Option<String>,
    /// Refuse results above this token count, without truncating.
    #[arg(long, global = true)]
    pub max_tokens: Option<usize>,
    /// Apply an explicit JSON profile file instead of the stored profile.
    #[arg(long, global = true)]
    pub rules: Option<PathBuf>,
    /// Keep these fields, separated by commas. Use user.login for a nested one and
    /// note? for one that some records lack.
    #[arg(long, global = true, visible_alias = "include", value_delimiter = ',')]
    pub keep: Option<Vec<String>>,
    /// Select records by JSON Pointer, e.g. /checks.
    #[arg(long, global = true, allow_hyphen_values = false)]
    pub rows: Option<String>,
    /// Compare using = != > >= < <= or ~ (contains). Repeat for AND.
    #[arg(long = "where", global = true, value_name = "FIELD=VALUE")]
    pub wheres: Option<Vec<String>>,
    /// Stable sort by a field, optionally descending with :desc or -FIELD.
    #[arg(
        long = "sort",
        id = "row_sort",
        allow_hyphen_values = true,
        value_name = "FIELD"
    )]
    pub sort: Option<String>,
    /// Return at most N matching records after sorting.
    #[arg(long = "limit", value_name = "N")]
    pub row_limit: Option<usize>,
    /// Return the number of matching records before applying --limit.
    #[arg(long, global = true)]
    pub count: bool,
    /// Return available field paths without values.
    #[arg(long, global = true)]
    pub keys: bool,
    /// Allow short status lines around one document and print them on stderr.
    #[arg(long, global = true)]
    pub mixed: bool,
    /// Leave out these fields, separated by commas. Use note? for one that some records lack.
    #[arg(long, global = true, value_delimiter = ',')]
    pub exclude: Option<Vec<String>>,
    /// Preserve top-level keys alongside selected records. Use next? for one that can be absent.
    #[arg(long, global = true, value_delimiter = ',')]
    pub retain: Option<Vec<String>>,
}

pub fn reference() -> String {
    use std::fmt::Write;
    let root = Cli::command();
    let mut out = String::from("Lyot command reference\nUse lyot COMMAND --help for options.\n");
    let mut groups = std::collections::BTreeMap::<_, Vec<_>>::new();
    for cmd in root.get_subcommands() {
        let group = match cmd.get_name() {
            "init" | "discover" | "try" | "demo" | "hello" | "setup" => "Start here",
            "stats" | "usage" | "reset-usage" => "Measure savings",
            "replay" | "history" | "search" | "show" | "raw" | "inspect" | "diff" | "delete"
            | "clear" | "more" | "sources" => "Find and recover",
            "run" | "profile" | "schema" | "add" | "remove" | "rename" | "transform" | "format"
            | "undo" | "reset" => "Filter and edit rules",
            _ => "Agents and maintenance",
        };
        groups.entry(group).or_default().push(cmd);
    }
    for group in [
        "Start here",
        "Filter and edit rules",
        "Measure savings",
        "Find and recover",
        "Agents and maintenance",
    ] {
        let _ = writeln!(out, "\n{group}");
        for cmd in &groups[group] {
            let _ = write!(
                out,
                "  {:14} {}",
                cmd.get_name(),
                cmd.get_about().map(ToString::to_string).unwrap_or_default()
            );
            for alias in cmd.get_all_aliases() {
                let _ = write!(out, " (alias {alias})");
            }
            out.push('\n');
            for sub in cmd.get_subcommands() {
                let _ = writeln!(
                    out,
                    "    {} {:12} {}",
                    cmd.get_name(),
                    sub.get_name(),
                    sub.get_about().map(ToString::to_string).unwrap_or_default()
                );
            }
        }
    }
    out.push_str("\nFilter options\n");
    for arg in root.get_arguments() {
        if let Some(long) = arg.get_long() {
            let _ = writeln!(
                out,
                "  --{long:15} {}",
                arg.get_help().map(ToString::to_string).unwrap_or_default()
            );
        }
    }
    out.push_str(
        "  -h, --help        Print help
  -V, --version     Print version
",
    );
    out
}

impl Cli {
    pub fn queries(&self) -> bool {
        self.sort.is_some() || self.row_limit.is_some() || self.count || self.keys
    }

    /// Whether an option chooses which data to show, and not only how.
    pub fn selects(&self) -> bool {
        self.rows.is_some()
            || self.keep.is_some()
            || self.exclude.is_some()
            || self.retain.is_some()
            || self.wheres.is_some()
            || self.queries()
    }
}

// Clap propagates globals before calling deferred builders. Keep flags usable
// on either side of the command but show only relevant ones in its help.
fn scoped_help(cmd: Command) -> Command {
    let name = cmd.get_name().to_owned();
    let name = if name == "update" && cmd.get_arguments().any(|a| a.get_id() == "check") {
        // Updating Lyot itself. Profile update is the one that takes view options.
        "self-update"
    } else if name == "install" && cmd.get_arguments().any(|a| a.get_id() == "min_tokens") {
        "hook-install"
    } else {
        name.as_str()
    };
    cmd.arg_required_else_help(false)
        .mut_args(|arg| {
            if !arg.is_global_set() {
                return arg;
            }
            let visible = match arg.get_id().as_str() {
                "json" => true,
                "source_override" => {
                    matches!(
                        name,
                        "run" | "resolve" | "benchmark" | "history" | "search" | "suggest"
                    )
                }
                "workspace" => !matches!(
                    name,
                    "demo"
                        | "hello"
                        | "init"
                        | "coverage"
                        | "try"
                        | "hook"
                        | "hook-install"
                        | "doctor"
                        | "skill"
                        | "install"
                        | "uninstall"
                        | "status"
                        | "self-update"
                ),
                "rows" if name == "try" => true,
                "mixed" => matches!(name, "try" | "run"),
                "input" => matches!(
                    name,
                    "apply"
                        | "try"
                        | "run"
                        | "benchmark"
                        | "replay"
                        | "diff"
                        | "present"
                        | "show"
                        | "learn"
                        | "repair"
                        | "update"
                ),
                "stateless" => matches!(name, "run" | "resolve" | "benchmark"),
                "cache_hours" => matches!(
                    name,
                    "apply"
                        | "run"
                        | "present"
                        | "hook-install"
                        | "claude"
                        | "init"
                        | "setup"
                        | "wrap"
                ),
                "stats" => matches!(name, "run" | "demo" | "replay" | "apply"),
                _ => matches!(
                    name,
                    "apply"
                        | "run"
                        | "resolve"
                        | "demo"
                        | "benchmark"
                        | "replay"
                        | "diff"
                        | "update"
                ),
            };
            arg.hide(!visible)
        })
        .mut_subcommands(|sub| sub.defer(scoped_help))
}

// Clap propagates a global list by replacing earlier occurrences at
// subcommand boundaries. Parse these as local copies instead and append
// them in argv order. A query limit has its own scope too, separate from
// history, search, usage and profile list pagination.
const LISTS: [&str; 4] = ["keep", "exclude", "retain", "wheres"];

fn command() -> Command {
    let root = Cli::command().mut_args(|arg| {
        if LISTS.contains(&arg.get_id().as_str()) {
            arg.global(false)
        } else {
            arg
        }
    });
    let options: Vec<_> = root
        .get_arguments()
        .filter(|a| {
            LISTS.contains(&a.get_id().as_str())
                || matches!(a.get_id().as_str(), "row_limit" | "row_sort")
        })
        .cloned()
        .collect();
    root.mut_subcommands(|sub| {
        let sub = match sub.get_name() {
            "run" | "resolve" | "demo" | "benchmark" | "replay" | "diff" => sub.args(&options),
            "try" => sub.args(options.iter().cloned().map(|a| a.hide(true))),
            "profile" => sub
                .args(
                    options
                        .iter()
                        .filter(|a| LISTS.contains(&a.get_id().as_str()))
                        .cloned()
                        .map(|a| a.hide(true)),
                )
                .mut_subcommands(|edit| {
                    if edit.get_name() == "update" {
                        edit.args(&options)
                    } else {
                        edit
                    }
                }),
            _ => sub,
        };
        parses_lists(sub, &options).defer(scoped_help)
    })
}

/// Every command still parses the lists, as it would a global option, so that
/// a misplaced one is called not valid for the command and not unknown.
fn parses_lists(cmd: Command, options: &[Arg]) -> Command {
    let missing: Vec<_> = options
        .iter()
        .filter(|a| LISTS.contains(&a.get_id().as_str()))
        .filter(|a| !cmd.get_arguments().any(|own| own.get_id() == a.get_id()))
        .cloned()
        .map(|a| a.hide(true))
        .collect();
    cmd.args(missing)
        .mut_subcommands(|sub| parses_lists(sub, options))
}

pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Cli, clap::Error> {
    let mut matches = command().try_get_matches_from(args)?;
    let trailing = matches.index_of("name").is_some_and(|name| {
        ["rows", "keep", "exclude", "retain", "wheres"]
            .into_iter()
            .filter_map(|id| matches.index_of(id))
            .any(|option| option < name)
    });
    let mut merged = LISTS.map(|id| {
        matches
            .remove_many::<String>(id)
            .map(Iterator::collect::<Vec<_>>)
    });
    let mut limit = matches.remove_one::<usize>("row_limit");
    let mut sort = matches.remove_one::<String>("row_sort");
    let mut scope = &matches;
    while let Some((_, next)) = scope.subcommand() {
        for (list, id) in merged.iter_mut().zip(LISTS) {
            if let Ok(Some(more)) = next.try_get_many::<String>(id) {
                list.get_or_insert_default().extend(more.cloned());
            }
        }
        if let Ok(Some(value)) = next.try_get_one::<usize>("row_limit") {
            limit = Some(*value);
        }
        if let Ok(Some(value)) = next.try_get_one::<String>("row_sort") {
            sort = Some(value.clone());
        }
        scope = next;
    }
    let mut cli = Cli::from_arg_matches_mut(&mut matches)?;
    [cli.keep, cli.exclude, cli.retain, cli.wheres] = merged;
    cli.row_limit = limit;
    cli.sort = sort;
    cli.trailing = trailing;
    Ok(cli)
}

/// Whether a filter with this name could never be used by its name, because
/// Lyot reads the word as a command of its own.
pub fn is_command(name: &str) -> bool {
    ["help", "version"].contains(&name) || Cli::command().find_subcommand(name).is_some()
}

/// Command names, for suggesting one.
pub fn commands() -> Vec<String> {
    let cli = Cli::command();
    let words = ["help", "version"].map(str::to_owned);
    cli.get_subcommands()
        .map(|c| c.get_name().to_owned())
        .chain(words)
        .collect()
}

/// Read `lyot help [COMMAND]...` and `lyot version` as --help and --version.
/// Fails with a hint for a command that does not exist.
pub fn spelled_out(argv: &mut Vec<OsString>) -> Result<(), String> {
    match argv.get(1).and_then(|word| word.to_str()) {
        Some("version") if argv[2..].iter().all(|word| word == "--json") => {
            argv.splice(1.., ["--version".into()]);
        }
        Some("help") => {
            let root = Cli::command();
            let mut cmd = &root;
            for word in argv[2..]
                .iter()
                .take_while(|w| !w.to_string_lossy().starts_with('-'))
            {
                let word = word.to_string_lossy();
                let Some(next) = cmd.find_subcommand(word.as_ref()) else {
                    let names: Vec<_> = cmd
                        .get_subcommands()
                        .map(|c| c.get_name().to_owned())
                        .collect();
                    let near = lyot::engine::nearest(&word, names.iter());
                    let near = near.map(|name| format!("Did you mean {name}? "));
                    return Err(format!(
                        "{}See all of them with lyot --help.",
                        near.unwrap_or_default()
                    ));
                };
                cmd = next;
            }
            argv.remove(1);
            argv.push("--help".into());
        }
        _ => (),
    }
    Ok(())
}

/// The command being typed and the options that its help lists. View options
/// parse everywhere, so the parser would suggest them for any command.
fn typed(unknown: &str, argv: &[OsString]) -> (String, Vec<String>) {
    let mut root = command();
    root.build();
    let mut cmd = &root;
    let mut name = "lyot".to_owned();
    for word in argv.iter().skip(1).filter_map(|w| w.to_str()) {
        if word == "--" || word.split('=').next() == Some(unknown) {
            break;
        }
        if let Some(next) = cmd.find_subcommand(word) {
            cmd = next;
            name.push(' ');
            name.push_str(cmd.get_name());
        }
    }
    let shown = cmd.get_arguments().filter(|a| !a.is_hide_set());
    let shown = shown.filter_map(|a| a.get_long().map(|long| format!("--{long}")));
    (name, shown.collect())
}

/// What people and agents type from habit, the options that do the same here,
/// and how. A guess only helps in a command that takes one of those options.
const GUESSES: [(&[&str], &[&str], &str); 7] = [
    (
        &["--select", "--fields", "--columns"],
        &["--keep"],
        "Use --keep a,b (commas, no spaces).",
    ),
    (
        &["--filter", "--query"],
        &["--where"],
        "Use --where 'field=value' (repeat --where for AND).",
    ),
    (&["--path"], &["--rows"], "Use --rows /pointer."),
    (&["--drop"], &["--exclude"], "Use --exclude field."),
    (
        &["-o", "--output", "-f"],
        &["--format"],
        "Use --format compact|table|lines|json.",
    ),
    (
        &["--file"],
        &["--keep", "--rows"],
        "Pass the file directly (lyot --keep a,b FILE), or use lyot try FILE.",
    ),
    (
        &["--save"],
        &["--timeout"],
        "To save a filter, pipe into it: your-command | lyot --keep a,b --save NAME.",
    ),
];

/// An unknown option that is safe to repeat. Only a short, plain name is, never
/// a value or anything that could be a secret or change the screen.
fn repeatable(option: &str) -> bool {
    let word = |s: &str| s.bytes().all(|b| b.is_ascii_lowercase() || b == b'-');
    match option.strip_prefix("--") {
        Some(name) => {
            option.len() <= 32 && name.starts_with(|c: char| c.is_ascii_lowercase()) && word(name)
        }
        None => {
            let letter = option.strip_prefix('-').unwrap_or_default();
            letter.len() == 1 && letter.bytes().all(|b| b.is_ascii_alphabetic())
        }
    }
}

/// Name an option that Lyot does not have, and the nearest thing that it does.
/// Nothing in the second place means that the message says it all.
fn unknown_option(option: &str, near: &str, argv: &[OsString]) -> (String, bool) {
    let (command, shown) = typed(option, argv);
    let named = if repeatable(option) {
        format!("Unknown option \"{option}\".")
    } else {
        "Unknown option.".into()
    };
    let guess = GUESSES.iter().find(|(words, instead, _)| {
        words.contains(&option) && instead.iter().any(|o| shown.iter().any(|s| s == o))
    });
    if let Some((_, _, hint)) = guess {
        return (format!("{named} {hint}"), true);
    }
    if shown.iter().any(|s| s == near) {
        return (format!("{named} Did you mean {near}?"), false);
    }
    (
        format!("{named} Run {command} --help to see options."),
        false,
    )
}

/// The number options that accept 0. For --expected and --base it means that no
/// version exists yet.
const ZERO: [&str; 5] = [
    "--base",
    "--cache-hours",
    "--retention-hours",
    "--offset",
    "--expected",
];

fn positive(arg: &str) -> String {
    format!("Supply a positive integer (1 or greater) for {arg}.")
}

// Never print the raw parser diagnostic. Unknown arguments and rejected
// values can include credentials, private paths or the wrapped command. The
// name of an unknown option is shown only if it is short and plain.
pub fn usage_error(error: &clap::Error, argv: &[OsString]) -> (String, Option<String>) {
    let mut complete = false;
    let context = |kind| error.get(kind).map(ToString::to_string).unwrap_or_default();
    let message = match error.kind() {
        ErrorKind::MissingRequiredArgument => {
            let required = context(ContextKind::InvalidArg);
            if required.contains("<ARGV>") {
                "Supply a program and its arguments after --.".into()
            } else if required.contains("<SOURCE>") {
                format!("Missing {required}. Pass the source name positionally.")
            } else {
                format!("Missing {required}.")
            }
        }
        ErrorKind::MissingSubcommand => format!(
            "Choose a command from {}.",
            context(ContextKind::ValidSubcommand)
        ),
        ErrorKind::InvalidSubcommand => "Unknown command.".into(),
        ErrorKind::ArgumentConflict => {
            let arg = context(ContextKind::InvalidArg);
            let prior = context(ContextKind::PriorArg);
            if arg == prior {
                format!("Supply {arg} only once.")
            } else {
                format!("Cannot combine {arg} and {prior}.")
            }
        }
        ErrorKind::ValueValidation | ErrorKind::InvalidValue => {
            let arg = context(ContextKind::InvalidArg);
            let choices = context(ContextKind::ValidValue);
            if !choices.is_empty() {
                format!("Choose a value for {arg} from {choices}.")
            } else if arg.starts_with("--seconds") {
                "Set --seconds to an integer from 10 to 86400.".into()
            } else if context(ContextKind::InvalidValue).is_empty() {
                format!("Missing value for {arg}.")
            } else {
                let typed = context(ContextKind::InvalidValue);
                let digits = |text: &str| text.bytes().all(|b| b.is_ascii_digit());
                let zero = ZERO.iter().any(|flag| arg.split(' ').next() == Some(flag));
                match typed.strip_prefix('-') {
                    Some(rest) if digits(rest) && zero => {
                        format!("Supply a non-negative integer (0 or greater) for {arg}.")
                    }
                    Some(rest) if digits(rest) => positive(&arg),
                    None if typed.bytes().all(|b| b == b'0') => positive(&arg),
                    None if digits(&typed) => format!("Supply a smaller integer for {arg}."),
                    _ => format!("Supply an integer for {arg}."),
                }
            }
        }
        _ => {
            let option = context(ContextKind::InvalidArg);
            let near = context(ContextKind::SuggestedArg);
            let number = option[1.min(option.len())..].starts_with(|c: char| c.is_ascii_digit());
            if option.starts_with('-') && !number {
                let (message, answered) = unknown_option(&option, &near, argv);
                complete = answered;
                message
            } else {
                "Unexpected argument or option.".into()
            }
        }
    };
    // The parser cannot require --agent, because LYOT_AGENT can stand in.
    let usage = context(ContextKind::Usage);
    let usage = if usage.contains(" schema repair ") && usage.contains("--apply") {
        usage.replace("--reason <REASON>", "--agent <AGENT> --reason <REASON>")
    } else {
        usage
    };
    let hint = if usage.is_empty() {
        "Run lyot --help or append --help to the command.".into()
    } else {
        usage
    };
    (message, (!complete).then_some(hint))
}

#[derive(Debug, Subcommand)]
pub enum Action {
    /// See which fields of your data cost the most, and get a filter to start from.
    #[command(after_help = "Try docker inspect web | lyot try
or lyot try report.xml for a file (JSON, JSONL, YAML, XML, TOML, CSV, TSV).
It prints field names, never values, and saves nothing. The filter it suggests
is picked by size and common names. You decide which fields matter.
Add --rows /orders to measure another list, or --input FORMAT to force a parser.")]
    Try {
        /// A structured file to read instead of stdin. A single - also means stdin.
        file: Option<PathBuf>,
    },
    /// Automatically intercept oversized structured responses in Claude Code.
    #[command(
        after_help = "One command to protect Claude Code from giant JSON, YAML, XML, TOML, or CSV outputs:
  lyot hook install
  lyot hook status
  lyot hook uninstall
For other agents use lyot init, or add --agent NAME."
    )]
    Hook {
        #[command(subcommand)]
        action: crate::hook::Command,
    },
    /// Find the coding agents on this computer and connect Lyot to them.
    #[command(
        after_help = "Lists every agent it finds, what Lyot can do there, and asks what to set up.
Hooks of others stay, and settings get a copy next to them before they change.
  lyot init --all                      # every agent found here, no question
  lyot init --agent codex,cursor
  lyot init --project --agent claude   # this project only
  lyot init --status
  lyot init --remove
A saved filter called init still works: your-command | lyot profile apply init"
    )]
    Init(crate::harnesses::init::Init),
    /// Run a command unchanged and shorten only large structured output.
    #[command(
        hide = true,
        after_help = "Agents call this through a hook. The exit code and stderr stay as they are,
and so does any output that is small, not structured or cannot be kept.
  lyot wrap -- gh api repos/OWNER/REPO/actions/runs
To filter output yourself, use lyot run."
    )]
    Wrap {
        /// Shorten structured output from this many tokens on (default: 2500).
        #[arg(long, value_parser = clap::value_parser!(u32).range(100..=1_000_000))]
        min_tokens: Option<u32>,
        #[arg(last = true)]
        argv: Vec<OsString>,
    },
    /// Print the agent skill as Markdown, or install it for your agents.
    #[command(after_help = "Set up your agents with lyot skill install")]
    Skill {
        #[command(subcommand)]
        action: Option<crate::skill_install::Command>,
        /// Show the full on-demand reference for tuning and sharing rules.
        #[arg(long)]
        full: bool,
    },
    /// Run one program by argv and filter its structured stdout. Child stderr is suppressed.
    #[command(
        after_help = "Put Lyot options before -- and the program and its arguments after it.
  lyot run --source ci.checks -- cat examples/checks.json
The program runs once with your privileges. Check upstream state before retrying.
If it fails, Lyot exits 1 and --json gives its own exit code as child_exit."
    )]
    Run {
        /// Also print the last lines of the program's stderr, up to 20 lines or 2 KiB. They can
        /// hold private data.
        #[arg(long)]
        show_stderr: bool,
        /// Stop the foreground command after 1 to 3600 seconds.
        #[arg(long, default_value_t = 60)]
        timeout: u64,
        #[arg(last=true,required=true,num_args=1..)]
        argv: Vec<OsString>,
    },
    /// View, import, update or restore saved filters.
    #[command(after_help = "Start with a local selection
  lyot profile update ci.checks --rows /checks --keep name,result --format table
  lyot ci.checks < examples/checks.json
  lyot profile show ci.checks")]
    Profile {
        #[command(subcommand)]
        action: Edit,
    },
    /// Estimate first-view savings from local tool results without writing history.
    Discover(crate::discover::Options),
    /// Show gross cuts, recovery reads and estimated net savings.
    #[command(
        after_help = "Totals and PNGs omit private names. --by source lists local names.
Use lyot usage --trend SOURCE for a single source's history."
    )]
    Stats(crate::usage::StatsOptions),
    /// Breakdown of saved tokens by source and daily UTC trends.
    #[command(
        after_help = "Counts every stateful filter and hook interception since the last reset.
Use --trend SOURCE --days 7|30|90 for a daily UTC breakdown.
Use --stateless on a filter to skip counting."
    )]
    Usage(crate::usage::Options),
    /// See a sample build report before and after filtering. Nothing is saved.
    #[command(
        after_help = "With --stats or view options it filters a small sample payload instead. With --json
you get both: the build report under report and the sample under output."
    )]
    Demo,
    /// Show the sample savings as text or save a picture.
    Hello {
        #[arg(long, value_name = "UNIX_MILLISECONDS", hide = true)]
        installed_at: Option<u64>,
        /// Write the card as a PNG and leave without a show.
        #[arg(long, value_name = "FILE", num_args=0..=1)]
        save: Option<Option<PathBuf>>,
        /// Replace a regular file at the explicit --save path.
        #[arg(long, requires = "save")]
        force: bool,
    },
    /// Review local settings and choose which agents to connect.
    #[command(
        after_help = "In a pipe, setup only reports settings unless you pass --non-interactive.
Example: lyot setup --non-interactive --min-tokens 3000 --cache-hours 1 --workspace work --agent codex --json"
    )]
    Setup(crate::setup::Options),
    /// Learn, compare or repair a local input schema for a named profile.
    Schema {
        #[command(subcommand)]
        action: crate::schema::Command,
    },
    /// Install the newest signed release over this copy.
    #[command(
        visible_alias = "upgrade",
        after_help = "Contacts get.lyot.dev only when you run it. Lyot never checks on its own.
It verifies the release signature first and keeps your filters and history.
To see what is new without installing it, use lyot update --check"
    )]
    Update {
        /// Only report whether a newer version exists.
        #[arg(long)]
        check: bool,
        /// Install this signed release, including a previous version.
        #[arg(long, value_name = "TAG")]
        version: Option<String>,
        /// Reinstall even if this version is already in place.
        #[arg(long, conflicts_with = "check")]
        force: bool,
    },

    /// Host hook for authorized JSON. Return original bytes if the view costs as much.
    #[command(hide = true)]
    Present {
        source: String,
        /// Include a one-time hint if savings cover it. Hosts track this per session.
        #[arg(long)]
        introduce: bool,
    },
    /// Find recent source names or inspect omitted paths for one cached run.
    #[command(hide = true)]
    More { id: Option<String> },
    /// Remove local lifetime token counters. History and profiles remain.
    #[command(hide = true)]
    ResetUsage {
        #[arg(long)]
        yes: bool,
    },
    /// Explain which local rule would apply without executing a command or reading stdin.
    #[command(
        hide = true,
        after_help = "Try lyot resolve -- gh pr list --json title,state
Use lyot resolve --source ci.checks to check a named pipe.
A broad source with a saved rule requires an explicit --source before running."
    )]
    Resolve {
        #[arg(last=true,num_args=1..)]
        argv: Vec<OsString>,
    },
    /// Compare available views on stdin or a retained run.
    #[command(
        hide = true,
        after_help = "Use --source or --stateless only with stdin. A retained ID supplies its own source."
    )]
    Benchmark {
        id: Option<String>,
        /// Add every view in full to --json, which can cost more than the input itself.
        #[arg(long)]
        include_text: bool,
    },
    /// List recent runs, newest first.
    #[command(hide = true)]
    History {
        #[arg(long, default_value_t = 50)]
        limit: usize,
        /// Restrict results to a recent interval, e.g. 30m, 1h or 7d.
        #[arg(long)]
        since: Option<String>,
    },
    /// Search retained text locally.
    #[command(hide = true)]
    Search {
        query: String,
        #[arg(long, default_value_t = 50)]
        limit: usize,
        /// Restrict results to a recent interval, e.g. 30m, 1h or 7d.
        #[arg(long)]
        since: Option<String>,
    },
    /// Retrieve one field by JSON Pointer from a retained input.
    #[command(hide = true)]
    Show {
        id: String,
        /// The field, as in /checks/0/name. Also accepted as --field.
        #[arg(value_name = "FIELD", conflicts_with = "field")]
        pointer: Option<String>,
        #[arg(long, required_unless_present = "pointer")]
        field: Option<String>,
    },
    /// Print the original JSON for a retained run.
    #[command(hide = true)]
    Raw { id: String },
    /// Show available and omitted paths without printing payload values.
    #[command(hide = true, alias = "explain")]
    Inspect { id: String },
    /// Render retained input with current rules or --original.
    #[command(
        hide = true,
        after_help = "Use view options only for a new rendering. --original returns the saved view."
    )]
    Replay {
        id: String,
        /// Return the saved filtered view.
        #[arg(long, group = "mode")]
        original: bool,
        /// Return the untouched input.
        #[arg(long, group = "mode")]
        raw: bool,
        /// Inspect field names without values.
        #[arg(long, group = "mode")]
        info: bool,
        /// Extract one field by JSON Pointer.
        #[arg(long, group = "mode", value_name = "POINTER")]
        path: Option<String>,
    },
    /// Compare retained and freshly rendered text on the same input.
    #[command(
        hide = true,
        alias = "compare",
        after_help = "View options apply only when comparing one saved run with a new rendering."
    )]
    Diff { id: String, other: Option<String> },
    /// Delete one run, including any cached material.
    #[command(hide = true)]
    Delete { id: String },
    /// Delete this workspace's history, preserving profiles.
    #[command(hide = true)]
    Clear {
        #[arg(long)]
        yes: bool,
    },
    /// List observed sources and review repeated lookups.
    #[command(hide = true)]
    Sources,
    /// Suggest fields from repeated lookups without modifying rules.
    #[command(hide = true)]
    Suggest,
    /// Include another field in a saved filter.
    #[command(hide = true)]
    Add {
        source: String,
        field: String,
        #[command(flatten)]
        attribution: Attribution,
    },
    /// Exclude a field or remove it from an inclusion list.
    #[command(hide = true)]
    Remove {
        source: String,
        field: String,
        #[command(flatten)]
        attribution: Attribution,
    },
    /// Rename a selected field in the output.
    #[command(hide = true)]
    Rename {
        #[command(flatten)]
        attribution: Attribution,
        source: String,
        field: String,
        to: String,
    },
    /// Apply upper, lower or length to a field.
    #[command(hide = true)]
    Transform {
        #[command(flatten)]
        attribution: Attribution,
        source: String,
        field: String,
        op: String,
    },
    /// Set a source output format.
    #[command(hide = true)]
    Format {
        source: String,
        #[arg(value_parser = |view: &str| Ok::<_, String>(canonical(view.into())))]
        view: String,
        #[command(flatten)]
        attribution: Attribution,
    },
    /// Restore the previous profile version.
    #[command(hide = true)]
    Undo {
        source: String,
        #[command(flatten)]
        attribution: Attribution,
    },
    /// Restore built-in behavior for a source.
    #[command(hide = true)]
    Reset {
        source: String,
        #[command(flatten)]
        attribution: Attribution,
    },
    /// Read or change local retention and maximum history size.
    #[command(hide = true)]
    Settings {
        /// Hours to keep inputs and results, from 0 to 720. 0 keeps metadata only and deletes
        /// saved inputs.
        #[arg(long, value_name = "HOURS")]
        retention_hours: Option<u32>,
        /// Runs to keep in history, from 1 to 10000. The oldest go first.
        #[arg(long, value_name = "RUNS")]
        max_entries: Option<usize>,
        /// Confirm a lower limit, which can delete saved runs or inputs.
        #[arg(long)]
        yes: bool,
    },
    /// Check the offline engine with a known sample, or the hooks that are set up.
    #[command(hide = true)]
    Doctor {
        /// Start every hook that is set up here with a sample event.
        #[arg(long)]
        hook: bool,
    },
}
#[derive(Debug, Args)]
pub struct Attribution {
    /// Self-reported agent label (or LYOT_AGENT). Requires --reason.
    #[arg(long, requires = "reason")]
    pub agent: Option<String>,
    /// Why this agent changed the rule. Keep this one line free of secrets.
    #[arg(long)]
    pub reason: Option<String>,
}

#[derive(Debug, Args)]
pub struct Update {
    #[command(flatten)]
    pub attribution: Attribution,
    pub source: String,
    /// Require this local version. Use 0 to create only.
    #[arg(long)]
    pub expected: Option<i64>,
    /// Remove the saved --where conditions. A new --where replaces them.
    #[arg(long, conflicts_with = "wheres")]
    pub clear_where: bool,
}
#[derive(Debug, Subcommand)]
pub enum Edit {
    /// Filter stdin with a saved profile, including names shared with commands.
    #[command(after_help = "your-command | lyot profile apply NAME")]
    Apply { source: String },
    /// Page through saved profiles by source name.
    List {
        #[arg(long, default_value = "")]
        query: String,
        #[arg(long, default_value_t = 0)]
        offset: u32,
        #[arg(long, default_value_t=25,value_parser=clap::value_parser!(u32).range(1..=100))]
        limit: u32,
    },
    /// Read the current local version and rules.
    Show { source: String },
    /// Show the latest local rule diff with its origin, without the whole profile.
    Changes { source: String },
    /// Print just the profile JSON for --rules or import.
    Export { source: String },
    /// List retained local revisions.
    Versions { source: String },
    /// Save view options as a new local version for this source.
    #[command(after_help = "Preview on a synthetic sample before saving
  lyot --stateless --rows /checks --keep name,result --format table < examples/checks.json
  lyot profile update ci.checks --rows /checks --keep name,result --format table --expected 0
Inspect with lyot profile show ci.checks. Restore with lyot undo ci.checks.")]
    Update(Update),
    /// Replace local rules from a regular JSON file.
    Import {
        #[command(flatten)]
        attribution: Attribution,
        source: String,
        file: PathBuf,
        #[arg(long)]
        expected: Option<i64>,
    },
    /// Restore the previous local profile as a new revision.
    Undo {
        source: String,
        #[command(flatten)]
        attribution: Attribution,
    },
    /// Save the built-in defaults as a new local revision.
    Reset {
        source: String,
        #[command(flatten)]
        attribution: Attribution,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distinct_source_arguments() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
        for args in [
            vec![
                "lyot",
                "profile",
                "update",
                "ci",
                "--include",
                "name,result",
            ],
            vec!["lyot", "add", "inbox", "id"],
        ] {
            let parsed = Cli::try_parse_from(args).expect("CLI shape");
            assert!(parsed.source.is_none());
        }
        assert_eq!(
            Cli::try_parse_from(["lyot", "run", "--source", "ci", "--", "cat"])
                .expect("override")
                .source
                .as_deref(),
            Some("ci")
        );
    }

    #[test]
    fn json_is_another_name_for_compact() {
        for typed in ["auto", "compact", "chat", "table", "lines", "json"] {
            let saved = if typed == "json" { "compact" } else { typed };
            for args in [
                vec!["lyot", "--format", typed],
                vec!["lyot", "demo", "--format", typed],
                vec!["lyot", "profile", "update", "ci", "--format", typed],
                vec!["lyot", "run", "--format", typed, "--", "cat"],
            ] {
                let opts = Cli::try_parse_from(args).expect("format");
                assert_eq!(opts.format.as_deref(), Some(saved));
            }
            let opts = Cli::try_parse_from(["lyot", "format", "ci", typed]).expect("format");
            assert!(matches!(opts.command, Some(Action::Format { view, .. }) if view == saved));
        }
        for typed in ["JSON", "yaml", ""] {
            assert!(Cli::try_parse_from(["lyot", "--format", typed]).is_err());
        }
        // What belongs to the wrapped program stays as typed.
        let run = Cli::try_parse_from(["lyot", "run", "--", "gh", "--format", "json"]);
        assert!(run.expect("run").format.is_none());
    }
}

#[cfg(test)]
#[test]
fn short_help_links_to_a_complete_reference() {
    assert!(ROOT_HELP.lines().count() <= 18);
    let full = reference();
    for cmd in Cli::command().get_subcommands() {
        let description = cmd.get_about().map(ToString::to_string).unwrap_or_default();
        assert!(full.contains(&format!("  {:14} {}", cmd.get_name(), description)));
    }
}
