//! Explicit local enrollment. Ordinary filtering never learns from traffic.
use crate::{
    agent_label,
    args::Attribution,
    encoded,
    engine::{
        self, InputFormat, Profile,
        contract::{Drift, NESTED, Shape, UNFIXED},
    },
    explain_as, read_input,
    store::{self, Stamp, Store},
};
use clap::Subcommand;
use serde_json::{Value, json};

const MISSING: &str = "Schema not found. Use lyot schema learn SOURCE with a trusted sample.";
const CONFLICT: &str =
    "Schema or profile conflict. Check schema show and profile show before retrying.";

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Validate a trusted sample from stdin and pin its paths and types locally.
    #[command(
        after_help = "Save a profile first. Use a representative sample with populated rows.
To replace an existing guard supply both --guard and --expected.
Field names may be sensitive. No raw values are saved by this command.
First enrollment upgrades this workspace to v2. Upgrade all clients that share it first."
    )]
    Learn {
        source: String,
        /// Current guard ID. Omit to create only.
        #[arg(long, requires = "expected")]
        guard: Option<i64>,
        /// Require this saved profile version.
        #[arg(long)]
        expected: Option<i64>,
        #[command(flatten)]
        attribution: Attribution,
    },
    /// Describe drift against stdin. Read compatible in the report. No writes.
    Diff { source: String },
    /// Show the active local schema including its field names.
    Show { source: String },
    /// List up to eight local schema revisions without listing their paths.
    History { source: String },
    /// Preview a verified rename against stdin. Use --apply to commit both revisions.
    #[command(
        after_help = "Use --from OLD --to NEW to map a single selected input field.
The output keeps its old name. Verify meaning independently before applying.
Use --expected PROFILE_VERSION --guard GUARD_ID --agent NAME --reason TEXT with --apply."
    )]
    Repair {
        source: String,
        /// The selected field that is gone.
        #[arg(long)]
        from: String,
        /// The new field that replaces it.
        #[arg(long)]
        to: String,
        /// Save the repair. Needs --expected and --guard from the preview, and --agent and --reason.
        #[arg(long,requires_all=["expected","guard","reason"])]
        apply: bool,
        #[arg(long)]
        expected: Option<i64>,
        #[arg(long)]
        guard: Option<i64>,
        #[command(flatten)]
        attribution: Attribution,
    },
    /// Restore a retained guard and its paired profile as two new local revisions.
    Rollback {
        source: String,
        #[arg(long)]
        to: i64,
        #[arg(long)]
        guard: i64,
        #[arg(long)]
        expected: i64,
        #[command(flatten)]
        attribution: Attribution,
    },
    /// Remove all retained schema baselines for this source. Preserves profile history.
    Forget {
        source: String,
        #[arg(long)]
        guard: i64,
        #[arg(long)]
        yes: bool,
    },
}

fn note(by: &Attribution, kind: &str) -> Result<Value, String> {
    let mut result = store::agent_note(
        agent_label(by.agent.as_deref())?.as_deref(),
        by.reason.as_deref(),
    )?
    .unwrap_or_else(|| json!({}));
    result["schema_action"] = json!(kind);
    Ok(result)
}

fn check(stamp: Stamp, guard: Option<i64>, version: Option<i64>) -> Result<(), String> {
    if guard.is_some_and(|v| v != stamp.guard) || version.is_some_and(|v| v != stamp.profile) {
        return Err(CONFLICT.into());
    }
    Ok(())
}

fn measure(input: &str, p: &Profile, hint: InputFormat) -> Result<Value, String> {
    let out =
        engine::preview_guarded_as(input, p, hint).map_err(|e| explain_as(input, p, e, hint))?;
    Ok(
        json!({"input":out.input_tokens,"output":out.output_tokens,"tokenizer":p.tokenizer,"format":out.format}),
    )
}

// Only suggest another rendering of an explicit column selection. JSON
// framing may change, so never adopt the cheapest one automatically.
fn smaller_view(input: &str, p: &Profile, measured: &Value, hint: InputFormat) -> Option<Value> {
    if p.keep.is_empty() || !matches!(p.format.as_str(), "compact" | "lines" | "table") {
        return None;
    }
    let cost = measured["output"].as_u64()?;
    let best = engine::benchmark_as(input, p, hint)
        .ok()?
        .into_iter()
        .filter(|item| matches!(item.format.as_str(), "compact" | "lines" | "table"))
        .min_by_key(|item| item.output_tokens)?;
    let size = u64::try_from(best.output_tokens).ok()?;
    (size < cost)
        .then(|| json!({"format":best.format,"output_tokens":size,"saved_tokens":cost-size}))
}

fn suggestion(
    diff: &Drift<'_>,
    old: &Shape,
    new: &Shape,
    p: &Profile,
    input: &str,
    hint: InputFormat,
) -> Option<Value> {
    if diff.count != 2 || diff.truncated {
        return None;
    }
    let key = |kind| {
        diff.changes
            .iter()
            .find(|c| c.kind == kind)?
            .path
            .rsplit('/')
            .next()
            .map(|k| k.replace("~2", "*").replace("~1", "/").replace("~0", "~"))
    };
    let (from, to) = (key("missing")?, key("added")?);
    let (_, fixed) = old.rename(new, p, &from, &to).ok()?;
    let tokens = measure(input, &fixed, hint).ok()?;
    Some(json!({"from":from,"to":to,"tokens":tokens,"requires_meaning_check":true}))
}

/// Say which commands get past a refusal, ready to run.
fn by_hand(error: String, source: &str, stamp: Stamp, p: &Profile, from: &str, to: &str) -> String {
    if error == UNFIXED {
        return format!("{error}\nRun: lyot format {source} table (or compact/lines), then retry.");
    }
    if error != NESTED {
        return error;
    }
    let renamed = |key: &String| {
        let (name, mark) = key.split_at(engine::bare(key).len());
        if name == from {
            return Some(format!("{to}{mark}"));
        }
        let above = name.strip_suffix(from).filter(|a| a.ends_with('.'))?;
        Some(format!("{above}{to}{mark}"))
    };
    let mut keep = "FIELDS".into();
    if !from.is_empty() && p.keep.iter().any(|k| renamed(k).is_some()) {
        let names = p
            .keep
            .iter()
            .map(|k| renamed(k).unwrap_or_else(|| k.clone()));
        keep = engine::shell(&names.collect::<Vec<_>>().join(","));
    }
    let next = stamp.profile + 1;
    format!(
        "{error}\nIf the new name means the same, select it and accept the new shape with a trusted sample:\n  lyot profile update {source} --keep {keep}\n  lyot schema learn {source} --guard {} --expected {next} < sample.json",
        stamp.guard
    )
}

/// Undo changes the view but not its guard. Say so when no input can pass both.
pub fn unmatched(db: &Store, source: &str) -> Result<Option<String>, String> {
    let snap = db.snapshot(source)?;
    let stamp = snap.stamp();
    let (Some(guard), Some(saved)) = (snap.guard, snap.profile) else {
        return Ok(None);
    };
    Ok((!guard.shape.serves(&saved.profile)).then(|| {
        format!(
            "Schema guard {0} does not fit this view, so {source} will refuse its input. To restore a guard with its view, pick an ID from lyot schema history {source} and run lyot schema rollback {source} --to ID --guard {0} --expected {1}.",
            stamp.guard, stamp.profile
        )
    }))
}

pub fn execute(
    db: &Store,
    cmd: &Command,
    hint: Option<InputFormat>,
    machine: bool,
) -> Result<String, String> {
    let source = match cmd {
        Command::History { source } => return encoded(&db.guard_history(source)?, machine),
        Command::Forget { source, guard, yes } => {
            if !yes {
                return Err("Use --yes to forget all retained schema revisions.".into());
            }
            db.forget_guards(source, *guard)?;
            return encoded(&json!({"source":source,"forgotten":true}), machine);
        }
        Command::Rollback {
            source,
            to,
            guard,
            expected,
            attribution,
        } => {
            let stamp = Stamp {
                profile: *expected,
                guard: *guard,
            };
            return encoded(
                &db.restore_guard(source, stamp, *to, note(attribution, "rollback")?)?,
                machine,
            );
        }
        Command::Learn { source, .. }
        | Command::Diff { source }
        | Command::Show { source }
        | Command::Repair { source, .. } => source,
    };
    let snap = db.snapshot(source)?;
    let stamp = snap.stamp();
    let profile = &snap
        .profile
        .as_ref()
        .ok_or("Profile not found. Use lyot profile update SOURCE first.")?
        .profile;
    let hint = hint.unwrap_or(profile.input_format);
    if let Command::Learn {
        guard,
        expected,
        attribution,
        ..
    } = cmd
    {
        check(stamp, Some(guard.unwrap_or(0)), *expected)?;
        let mut metadata = note(attribution, "learn")?;
        let raw = read_input()?;
        let input = crate::document(&raw, profile.mixed)?;
        let shape = engine::learn_shape_as(input, profile, hint)?;
        let sample = measure(input, profile, hint)?;
        metadata["sample"] = sample.clone();
        let mut result = db.install_guard(source, stamp, &shape, None, metadata)?;
        result["sample"] = sample;
        return encoded(&result, machine);
    }
    let current = snap.guard.ok_or(MISSING)?;
    let mut result = json!({"source":source,"guard":stamp.guard,"profile_version":stamp.profile,"fingerprint":current.fingerprint});
    match cmd {
        Command::Show { .. } => {
            result["paired_profile"] = json!(current.profile_version);
            result["shape"] = json!(current.shape);
            result["note"] = current.note;
        }
        Command::Diff { .. } => {
            let raw = read_input()?;
            let input = crate::document(&raw, profile.mixed)?;
            let actual = Shape::inspect_rows(input, hint, profile)?;
            let drift = current.shape.diff(&actual);
            let tokens = measure(input, profile, hint);
            result["compatible"] = json!(drift.count == 0 && tokens.is_ok());
            result["observed"] = json!(actual.fingerprint()?);
            result["drift"] = json!(drift);
            result["rename_candidate"] = json!(suggestion(
                &drift,
                &current.shape,
                &actual,
                profile,
                input,
                hint
            ));
            match tokens {
                Ok(sample) => {
                    if drift.count == 0 {
                        result["smaller_view"] = json!(smaller_view(input, profile, &sample, hint));
                    }
                    result["sample"] = sample;
                }
                Err(e) => result["profile_error"] = json!(e),
            }
        }
        Command::Repair {
            from,
            to,
            apply,
            expected,
            guard,
            attribution,
            ..
        } => {
            check(stamp, *guard, *expected)?;
            let raw = read_input()?;
            let input = crate::document(&raw, profile.mixed)?;
            let actual = Shape::inspect_rows(input, hint, profile)?;
            let (shape, fixed) = current
                .shape
                .rename(&actual, profile, from, to)
                .map_err(|e| by_hand(e, source, stamp, profile, from, to))?;
            let tokens = measure(input, &fixed, hint)?;
            if *apply {
                let mut metadata = note(attribution, "repair")?;
                metadata["mapping"] = json!({"from":from,"to":to});
                metadata["sample"] = tokens.clone();
                result = db.install_guard(source, stamp, &shape, Some(&fixed), metadata)?;
            }
            result["applied"] = json!(apply);
            result["profile"] = json!(fixed);
            result["sample"] = tokens;
        }
        _ => return Err("Unsupported schema command.".into()),
    }
    encoded(&result, machine)
}
