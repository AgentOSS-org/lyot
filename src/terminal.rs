//! What a person sees. Pipes and --json never reach this module, so scripts
//! and agents keep the plain output. Every line fits 80 columns and still
//! reads correctly with styling off.
use lyot::{
    engine::{self, Costs, Profile},
    store::{Recap, Stats, Tally},
};
use std::{
    env,
    fmt::Write,
    io::{self, IsTerminal},
};

const REPORT: &str = include_str!("../examples/build-report.json");
const COLUMNS: usize = 80;
const BAR: i64 = 40;
const FIELDS: usize = 6;
/// Rows of fields, nested ones included.
const LINES: usize = 8;
/// Name width that leaves room for the rest on an 80x24 screen.
const NAME: usize = 38;
/// Smaller fields, by name only.
const NAMES: usize = 60;

pub fn attached() -> bool {
    io::stdout().is_terminal()
}

/// Bold only. It survives light, dark and monochrome themes.
fn strong(text: &str, style: bool) -> String {
    if style {
        format!("\u{1b}[1m{text}\u{1b}[0m")
    } else {
        text.to_owned()
    }
}
pub fn styled() -> bool {
    env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
        && env::var_os("TERM").map_or_else(windows_terminal, |v| v != "dumb")
}

// Windows sets no TERM. Windows Terminal shows bold text and names itself. An
// old console can print the codes instead, so it gets plain text.
fn windows_terminal() -> bool {
    env::var_os("WT_SESSION").is_some()
}

pub fn commas(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::from(if n < 0 { "-" } else { "" });
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn plural(n: i64, one: &str) -> String {
    format!("{} {one}{}", commas(n), if n == 1 { "" } else { "s" })
}

/// Eighth-cell resolution. Any nonzero amount stays visible.
fn bar(value: i64, largest: i64) -> String {
    const PARTS: [&str; 8] = ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];
    if value <= 0 || largest <= 0 {
        return String::new();
    }
    let (value, largest) = (i128::from(value), i128::from(largest));
    let eighths = ((value * i128::from(BAR) * 8 + largest / 2) / largest).max(1);
    let full = usize::try_from(eighths / 8).unwrap_or_default();
    let part = usize::try_from(eighths % 8).unwrap_or_default();
    format!("{}{}", "█".repeat(full), PARTS[part])
}

fn bars(input: i64, output: i64) -> String {
    let largest = input.max(output);
    let (before, after) = (commas(input), commas(output));
    let width = before.len().max(after.len());
    format!(
        "  original  {:<40}  {before:>width$} tokens\n  filtered  {:<40}  {after:>width$} tokens",
        bar(input, largest),
        bar(output, largest),
    )
}

/// The legacy usage report only measures the initial filtering step.
pub fn gross_headline(t: Tally, style: bool) -> String {
    if t.saved() <= 0 {
        return headline(t, style);
    }
    format!(
        "{} cut by filtering · {} less · {}",
        strong(&plural(t.saved(), "token"), style),
        crate::usage::reduction(t.input, t.output),
        plural(t.calls, "call")
    )
}

/// One line that stays true when a filter added tokens instead of removing them.
pub fn headline(t: Tally, style: bool) -> String {
    let saved = t.net();
    let calls = plural(t.calls, "call");
    match saved {
        0 => format!("No change in tokens across {calls}"),
        1.. => format!(
            "{} saved net · {} less · {calls}",
            strong(&plural(saved, "token"), style),
            crate::usage::reduction(t.input, t.delivered()),
        ),
        _ => format!(
            "{} · {calls}",
            strong(
                &format!("+{} more tokens", commas(saved.saturating_neg())),
                style
            )
        ),
    }
}

/// The view that the demo shows, and the options that make it.
pub fn report() -> Result<(&'static str, engine::Output), String> {
    let profile = Profile {
        format: "table".into(),
        rows: "/failures".into(),
        keep: vec!["job".into(), "error".into()],
        ..Profile::default()
    };
    let command = "lyot --rows /failures --keep job,error --format table";
    Ok((command, engine::render(REPORT, &profile)?))
}

pub fn demo(style: bool) -> Result<String, String> {
    let (_, view) = report()?;
    let count = |n: usize| i64::try_from(n).map_err(|_| "Invalid token count.".to_owned());
    let (input, output) = (count(view.input_tokens)?, count(view.output_tokens)?);
    let shown = 4;
    let lines = REPORT.lines().count();
    let mut text = format!(
        "SAMPLE · A build failed. Your agent would read {} lines of JSON:\n",
        commas(count(lines)?)
    );
    for line in REPORT.lines().take(shown) {
        let _ = writeln!(text, "  {line}");
    }
    let hidden = count(lines.saturating_sub(shown))?;
    let _ = write!(
        text,
        "  ... {} more lines\n\nWith Lyot it reads this (one line, wrapped here):\n  {}\n\n{}\n\n",
        commas(hidden),
        view.text
            .replace("\"rows\":[[", "\"rows\":[\n    [")
            .replace("],[", "],\n    ["),
        bars(input, output),
    );
    let _ = write!(
        text,
        "{} All three errors are still there.
Sample data, counted just now with {}. Nothing was saved or sent.

See what your own JSON costs:
  your-command | lyot try",
        strong(
            &format!("{}x less to read.", commas(input / output.max(1))),
            style
        ),
        Profile::default().tokenizer,
    );
    Ok(text)
}

fn wrapped(text: &str, wrap: bool) -> String {
    if wrap { fold(text) } else { text.into() }
}

/// Break a sentence at spaces so it fits the screen.
fn fold(text: &str) -> String {
    let mut out = String::new();
    let mut used = 0;
    for word in text.split(' ') {
        let len = word.chars().count();
        if used > 0 && used + 1 + len > COLUMNS {
            out.push('\n');
            used = 0;
        } else if used > 0 {
            out.push(' ');
            used += 1;
        }
        out.push_str(word);
        used += len;
    }
    out
}

/// What is beside the records: other lists, and names that --retain can keep.
fn around(c: &Costs, wrap: bool) -> String {
    if c.rows.is_empty() || c.reshape.is_some() {
        return String::new();
    }
    let mut out = String::new();
    let mut add = |label: &str, items: &[String], most: usize| {
        let line = |n: usize| match items.len() - n {
            0 => format!("{label}: {}", items[..n].join(", ")),
            more => format!("{label}: {} and {more} more", items[..n].join(", ")),
        };
        let fits = |n: &usize| !wrap || line(*n).chars().count() <= COLUMNS;
        if let Some(n) = (1..=items.len().min(most)).rev().find(fits) {
            let _ = writeln!(out, "{}", line(n));
        }
    };
    let lists = c.other_lists.iter();
    let lists = lists.map(|l| format!("{} ({})", engine::shell(&l.rows), l.records));
    add("Other lists", &lists.collect::<Vec<_>>(), 5);
    // A list has its own line above, with its size.
    let listed = |k: &&String| {
        let rows = format!("/{}", k.replace('~', "~0").replace('/', "~1"));
        c.other_lists.iter().any(|l| l.rows == rows)
    };
    let keys = c.outside_keys.iter().filter(|k| !listed(k)).cloned();
    add(
        "Top-level keys for --retain",
        &keys.collect::<Vec<_>>(),
        NAMES,
    );
    out
}

/// Costs of an unfamiliar document. `wrap` breaks a long command for a person.
/// Without it the command stays on one line, for scripts and agents.
pub fn costs(c: &Costs, file: bool, wrap: bool, style: bool) -> Result<String, String> {
    let count = |n: usize| i64::try_from(n).map_err(|_| "Invalid token count.".to_owned());
    let input = count(c.input_tokens)?;
    let total = plural(input, "token");
    let kind = c
        .input_format
        .map(|f| format!(" ({f})"))
        .unwrap_or_default();
    if c.records == 0 {
        let note = c.note.as_deref().unwrap_or_default();
        return Ok(fold(&format!("{total}{kind}. {note}")));
    }
    let place = if c.rows.is_empty() {
        String::new()
    } else {
        format!(" at {}", c.rows)
    };
    let mut text = format!(
        "{}{place}{kind}. The whole input is {total}.\n\n",
        if c.reshape.is_some() {
            format!("{} entries keyed by name", commas(count(c.records)?))
        } else {
            plural(count(c.records)?, "record")
        }
    );

    let mark = |f: &engine::Field| if f.records < c.records { "*" } else { "" };
    // Longer ones are rare, and cut short here. --json has them.
    let long = |name: &str| name.len() > 64;
    let shown_name = |f: &engine::Field| {
        if long(&f.name) && !f.shortened {
            engine::shorten(&f.name)
        } else {
            f.name.clone()
        }
    };
    let mut rows = Vec::with_capacity(LINES + 2);
    let mut partial = None;
    let (mut top, mut listed) = (0, 0);
    let around = around(c, wrap);
    // A person gets one screen. Captured output has room for a little more.
    let lines = if wrap {
        LINES - 3 - around.lines().count()
    } else {
        LINES
    };
    for f in &c.fields {
        // The last one takes the line that would only count it.
        let last = c.field_count == top + 1;
        if (rows.len() >= lines || top >= FIELDS) && !last {
            break;
        }
        top += 1;
        partial = partial.or((f.records < c.records && !long(&f.name)).then_some(&f.name));
        rows.push((format!("{}{}", shown_name(f), mark(f)), count(f.tokens)?));
        listed += count(f.tokens)?;
        // Part of the line above, so these never count towards the total.
        let large = |i: &&engine::Field| i.tokens * 20 >= c.input_tokens;
        let large = f.inside.iter().filter(large);
        for inner in large.take(if last {
            0
        } else if wrap {
            1
        } else {
            3
        }) {
            rows.push((
                format!("  {}{}", inner.name, mark(inner)),
                count(inner.tokens)?,
            ));
        }
    }
    let (shown, rest) = c.fields.split_at(top);
    let outside = count(c.outside_tokens)?;
    let hidden = count(c.field_count - shown.len())?;
    if hidden > 0 {
        rows.push((plural(hidden, "more field"), input - listed - outside));
    }
    if outside > 0 {
        let label = if c.reshape.is_some() {
            "(entry names and the rest)"
        } else if c.rows.is_empty() {
            if c.input_format.is_some_and(|f| f != "JSONL") {
                "(markup and spacing)"
            } else {
                "(brackets and spacing)"
            }
        } else if c.records == 1 {
            "(the rest of the input)"
        } else {
            "(outside this list)"
        };
        rows.push((label.into(), outside));
    }
    let largest = rows.iter().map(|r| r.1).max().unwrap_or_default();
    let name = rows
        .iter()
        .map(|r| r.0.chars().count())
        .filter(|n| *n <= NAME)
        .max()
        .unwrap_or_default()
        .max(5);
    let width = total.len() - " tokens".len();
    let width = width.max(6);
    let _ = writeln!(text, "{:<name$}  {:>width$}  SHARE", "FIELD", "TOKENS");
    for (label, tokens) in &rows {
        // A long name gets its own line. Cutting it would hide what to type.
        if label.chars().count() > name {
            let _ = write!(text, "{label}\n{:name$}", "");
        } else {
            let _ = write!(text, "{label:<name$}");
        }
        let bar: String = bar(*tokens, largest * 2);
        let share = crate::usage::share(*tokens, input);
        let line = format!("  {:>width$}  {share:>5}  {bar}", commas(*tokens));
        let _ = writeln!(text, "{}", line.trim_end());
    }
    text.push_str(&around);
    if !rest.is_empty() {
        let names: Vec<_> = rest
            .iter()
            .take(NAMES)
            .map(|f| format!("{}{}", shown_name(f), mark(f)))
            .collect();
        let list = |n: usize| {
            let more = match c.field_count - top - n {
                0 => String::new(),
                more => format!(" and {more} more"),
            };
            format!("Also here: {}{more}.", names[..n].join(", "))
        };
        let fits = |n: &usize| !wrap || fold(&list(*n)).lines().count() <= 2;
        let most = (1..=names.len()).rev().find(fits).unwrap_or(1);
        partial = partial.or(rest[..most]
            .iter()
            .find(|f| f.records < c.records && !long(&f.name))
            .map(|f| &f.name));
        let _ = writeln!(text, "{}", wrapped(&list(most), wrap));
    }
    // An agent types these names, so show what a large field holds. A person
    // gets one screen, and the names appear once they keep a nested field.
    for f in c.fields.iter().filter(|_| !wrap) {
        let most = f.tokens * 2 >= c.input_tokens;
        let long = f.inside.len() + f.inside_unlisted > NAMES / 2;
        if f.inside.is_empty() || f.keyed {
            continue;
        }
        let shown = f.inside.len().min(if long && !most { 8 } else { NAMES });
        let names = f.inside.iter().take(shown).map(|i| {
            let name = i.name.strip_prefix(&f.name).unwrap_or(&i.name);
            format!("{}{}", name.trim_start_matches('.'), mark(i))
        });
        let more = match (f.inside.len() + f.inside_unlisted).saturating_sub(shown) {
            0 => String::new(),
            more => format!(" and {more} more"),
        };
        let names = names.collect::<Vec<_>>().join(", ");
        let _ = writeln!(text, "Inside {}: {names}{more}.", f.name);
        let missing = f.inside.iter().take(shown).find(|i| i.records < c.records);
        partial = partial.or(missing.map(|i| &i.name));
    }
    if let Some(name) = partial {
        let note =
            format!("* Missing from some records. Add ? to keep one anyway, as in \"{name}?\".");
        let _ = writeln!(text, "{}", wrapped(&note, wrap));
    }

    if let Some(note) = &c.note {
        let _ = write!(text, "\n{}", fold(note));
    }
    if let Some(end) = &c.reshape {
        let mut command = format!("your-command | {end}");
        if wrap && command.chars().count() > COLUMNS - 2 {
            command = format!(
                "your-command |\n    {}",
                end.replace(" | lyot try", " |\n    lyot try")
            );
        }
        let _ = write!(text, "\n  {command}");
    }
    let Some(s) = &c.suggestion else {
        return Ok(text);
    };
    let output = count(s.output_tokens)?;
    let less = if input / output.max(1) >= 2 {
        format!("{}x less to read.", commas(input / output.max(1)))
    } else {
        format!("{} less to read.", crate::usage::reduction(input, output))
    };
    let left = c.fields.iter().find(|f| {
        let kept = |k: &String| engine::bare(k) == f.name;
        !s.keep.iter().any(kept)
    });
    // Leaving out nearly everything is easy, and no reason to boast.
    let less = match left {
        Some(f) if !s.keep.is_empty() && f.tokens * 10 >= c.input_tokens * 9 => String::new(),
        _ => format!("{} ", strong(&less, style)),
    };
    let mut command = s.command.clone();
    if wrap && command.chars().count() > COLUMNS - 2 {
        command = command.replacen(" --keep", " \\\n    --keep", 1);
    }
    if s.keep.is_empty() {
        let _ = write!(
            text,
            "
A tighter layout still helps, and it keeps every field. {}:
  {command}

{}

{less}Nothing was saved or sent.",
            if file { "Run" } else { "Swap \"lyot try\" for" },
            bars(input, output),
        );
    } else {
        let _ = write!(
            text,
            "\n{} this, then change --keep to the fields you need:
  {command}

{}

{less}Keeps {} of {}{}.
{}
Picked by size and common name. Nothing was saved or sent.",
            if file { "Run" } else { "Swap \"lyot try\" for" },
            bars(input, output),
            s.keep.len(),
            plural(count(c.field_count)?, "field"),
            match c.records {
                _ if c.rows.is_empty() => String::new(),
                1 => format!(", and nothing outside {}", c.rows),
                _ => ", and nothing outside the list".into(),
            },
            fold(&match left {
                Some(f) => format!(
                    "Biggest {}field left out: {}, {} of the input. You decide what matters.",
                    // A name that is not safe to print is only counted.
                    if c.unlisted_tokens > f.tokens {
                        "listed "
                    } else {
                        ""
                    },
                    shown_name(f),
                    crate::usage::share(count(f.tokens)?, input)
                ),
                None => "You decide what matters.".into(),
            }),
        );
    }
    Ok(text)
}

/// Totals only. This is the view people share, so no names and no data.
pub fn stats(recap: &Recap, retained: Stats, style: bool) -> String {
    let all = recap.all;
    if all.calls == 0 && all.recovery_reads == 0 {
        return "Nothing counted yet.\n\nTry lyot discover --days 7 or pipe a result into lyot try.".into();
    }
    let mut text = format!("{}\n\n", headline(all, style));
    let largest = all.input.max(all.delivered()).max(1);
    for (label, n) in [
        ("Original", all.input),
        ("First view", all.output),
        ("Recovered", all.recovered_tokens),
        ("Total output", all.delivered()),
    ] {
        let width = (i128::from(n) * 32 / i128::from(largest)).max(i128::from(n > 0));
        let bar = "#".repeat(usize::try_from(width).unwrap_or_default());
        let _ = writeln!(text, "  {label:<13} {bar:<32} {:>14}", commas(n));
    }
    let _ = writeln!(
        text,
        "Gross cuts {} · {} · net saved {}",
        commas(all.saved()),
        plural(all.recovery_reads, "recovery read"),
        commas(all.net())
    );
    let row = |name: &str, t: Tally| {
        vec![
            name.to_owned(),
            commas(t.calls),
            commas(t.saved()),
            commas(t.recovered_tokens),
            commas(t.net()),
        ]
    };
    if recap.today == all && recap.week == all {
        text.push_str("\nAll of it today (UTC).\n");
    } else {
        let _ = writeln!(
            text,
            "\n{}",
            table(
                ["", "CALLS", "GROSS", "RECOVERED", "NET"],
                &[
                    row("today (UTC)", recap.today),
                    row("last 7 days", recap.week),
                    row("all time", all),
                ],
            )
        );
    }
    if !recap.formats.is_empty() {
        let format_rows: Vec<_> = recap
            .formats
            .iter()
            .map(|f| {
                vec![
                    f.format.clone(),
                    commas(f.calls),
                    commas(f.input),
                    commas(f.output),
                    commas(f.tally().saved()),
                ]
            })
            .collect();
        let _ = writeln!(
            text,
            "\n{}",
            table(
                ["FORMAT", "CALLS", "ORIGINAL", "FILTERED", "GROSS"],
                &format_rows,
            )
        );
    }
    text.push_str("\nLocal token estimate · observed reads only · model delivery unknown");
    // Retained history may cover fewer calls than lifetime counters.
    let runs = i64::try_from(retained.runs).unwrap_or(i64::MAX);
    if runs != all.calls || retained.cached > 0 {
        let _ = write!(
            text,
            "\nHistory holds {}, {} with saved input.",
            plural(runs, "run"),
            retained.cached
        );
    }
    text.push_str("\nlyot stats --by source    lyot stats --daily    lyot stats --save");
    text
}

/// Left-align the name, right-align the numbers. A name too long for the
/// line gets its own, because a shortened name cannot be typed back.
pub fn table<const N: usize>(head: [&str; N], rows: &[Vec<String>]) -> String {
    let wide = |i: usize| {
        rows.iter()
            .filter_map(|r| r.get(i))
            .map(|c| c.chars().count())
            .chain([head[i].len()])
            .max()
            .unwrap_or_default()
    };
    let widths: Vec<usize> = (1..N).map(wide).collect();
    let numbers: usize = widths.iter().map(|w| w + 2).sum();
    let room = COLUMNS.saturating_sub(numbers).max(1);
    let name = rows
        .iter()
        .filter_map(|r| r.first())
        .map(String::len)
        .filter(|n| *n <= room)
        .chain([head[0].len()])
        .max()
        .unwrap_or_default();
    let line = |cells: &[&str]| {
        let first = cells.first().copied().unwrap_or_default();
        let mut out = if first.len() > name {
            format!("{first}\n{:name$}", "")
        } else {
            format!("{first:<name$}")
        };
        for (cell, w) in cells.iter().skip(1).zip(&widths) {
            let _ = write!(out, "  {cell:>w$}");
        }
        out
    };
    let mut lines = vec![line(&head)];
    for row in rows {
        lines.push(line(&row.iter().map(String::as_str).collect::<Vec<_>>()));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tally(calls: i64, input: i64, output: i64) -> Tally {
        Tally {
            calls,
            input,
            output,
            ..Tally::default()
        }
    }
    const RETAINED: Stats = Stats {
        runs: 2,
        input_tokens: 0,
        output_tokens: 0,
        cached: 0,
    };
    fn fits(text: &str) {
        for line in text.lines() {
            assert!(line.chars().count() <= COLUMNS, "{line}");
            assert_eq!(line, line.trim_end());
        }
    }

    #[test]
    fn demo_shows_the_published_sample_to_scale() {
        let text = demo(false).unwrap();
        fits(&text);
        // The whole comparison and the next prompt fit a 24-row terminal.
        assert!(text.lines().count() <= 23);
        for part in [
            "1,119 lines of JSON",
            "1,115 more lines",
            "8,826 tokens",
            " 30 tokens",
            "294x less",
        ] {
            assert!(text.contains(part), "{part}\n{text}");
        }
        for error in ["Payment timeout", "Index missing", "Health check failed"] {
            assert_eq!(text.matches(error).count(), 1);
        }
        assert_eq!(bar(8826, 8826), "█".repeat(40));
        assert_eq!(bar(30, 8826), "▏");
        assert_eq!(
            demo(true)
                .unwrap()
                .replace("\u{1b}[1m", "")
                .replace("\u{1b}[0m", ""),
            text
        );
    }

    #[test]
    fn a_long_name_is_cut_short_and_never_left_out() {
        let long = "très_long_nom_de_champ_".repeat(20);
        let row = |i: usize| {
            format!(
                r#"{{"id":{i},"plant":"p{i}","supplier":{{"name":"n","city":"c"}},"{long}":{{"x":1}}}}"#
            )
        };
        let rows: Vec<_> = (0..9).map(row).collect();
        let found = engine::costs(&format!("[{}]", rows.join(","))).unwrap();
        let first = &found.fields[0];
        assert!(first.shortened && first.name.starts_with("très_long"));
        assert!(first.name.ends_with('…') && first.inside.is_empty());
        assert_eq!((found.unlisted_tokens, found.fields.len()), (0, 4));
        for wrap in [true, false] {
            let text = costs(&found, false, wrap, false).unwrap();
            fits(&text);
            let said = format!("Biggest field left out: {}", first.name);
            assert!(text.replace('\n', " ").contains(&said), "{text}");
            assert!(!text.contains("more field"), "{text}");
        }
        // A filter can still name this one, so --json has all of it.
        let name = "n".repeat(200);
        let input = format!("[{}]", rows.join(",")).replace(&long, &name);
        let found = engine::costs(&input).unwrap();
        assert!(found.fields.iter().any(|f| f.name == name && !f.shortened));
        assert!(!costs(&found, false, false, false).unwrap().contains(&name));
    }

    #[test]
    fn the_last_field_is_named_and_not_counted() {
        for (count, wrap) in [(6, true), (7, false)] {
            let row = (0..count).map(|i| format!(r#""field_{i}":"some words here {i}""#));
            let row = row.collect::<Vec<_>>().join(",");
            let found = engine::costs(&format!("[{{{row}}},{{{row}}}]")).unwrap();
            let text = costs(&found, false, wrap, false).unwrap();
            assert!(!text.contains("more field"), "{text}");
            assert!(!text.contains("Also here"), "{text}");
            let last = format!("\nfield_{} ", count - 1);
            assert!(text.contains(&last), "{text}");
        }
    }

    #[test]
    fn costs_fit_the_screen_and_name_no_values() {
        let long = "n".repeat(60);
        let mut record = format!(
            r#""id":7,"{long}":"canary","maybe":"canary","big":"{}""#,
            "canary ".repeat(200)
        );
        for i in 0..40 {
            let _ = write!(record, r#","extra_{i}":"canary {i}""#);
        }
        let other = record.replace(r#""maybe":"canary","#, "");
        let input = format!(r#"{{"page":1,"items":[{{{record}}},{{{other}}}]}}"#);
        let text = costs(&engine::costs(&input).unwrap(), false, true, false).unwrap();
        fits(&text);
        assert!(text.lines().count() <= 24, "{text}");
        assert!(text.contains("Biggest field left out: big, "));
        assert!(!text.contains("canary"));
        assert!(text.starts_with("2 records at /items."));
        for part in [
            "40 more fields",
            " and 26 more.",
            "(outside this list)",
            "You decide what matters",
            "\n  lyot --stats --rows /items --keep id",
        ] {
            assert!(text.contains(part), "{part}\n{text}");
        }
        // Whoever captures this may need any name, so it lists them all.
        let text = costs(&engine::costs(&input).unwrap(), false, false, false).unwrap();
        for part in ["38 more fields", "extra_39, ", "maybe*", "as in \"maybe?\""] {
            assert!(text.contains(part), "{part}\n{text}");
        }
        assert!(!text.contains("canary"));
        let secret = format!(r#"[{{"token":"{}"}}]"#, "canary ".repeat(60));
        let map = r#"{"dependencies":{"canary-a":{"name":"x","size":1},"canary-b":{"name":"y","size":2}}}"#;
        for input in ["[1,2,3]", "7", "[]", "{}", r#"[{"a":1},2]"#, &secret, map] {
            let text = costs(&engine::costs(input).unwrap(), false, true, false).unwrap();
            fits(&text);
            assert!(!text.contains("less to read"), "{text}");
            assert!(!text.contains("canary"), "{text}");
        }
    }

    #[test]
    fn stats_stay_true_and_narrow() {
        let one = tally(2, 17_652, 71);
        let first = stats(
            &Recap {
                today: one,
                week: one,
                all: one,
                formats: Vec::new(),
            },
            RETAINED,
            false,
        );
        fits(&first);
        assert!(first.starts_with("17,581 tokens saved net · 99.6% less · 2 calls"));
        assert!(first.contains("All of it today"));
        let big = tally(98_765_432, 987_654_321_098, 12_345_678_901);
        let later = stats(
            &Recap {
                today: tally(0, 0, 0),
                week: one,
                all: big,
                formats: Vec::new(),
            },
            RETAINED,
            false,
        );
        fits(&later);
        assert!(later.contains("last 7 days"));
        assert!(stats(&Recap::default(), RETAINED, false).starts_with("Nothing counted yet."));
        assert_eq!(headline(tally(1, 10, 13), false), "+3 more tokens · 1 call");
        assert_eq!(
            headline(tally(3, 5, 5), false),
            "No change in tokens across 3 calls"
        );
    }

    #[test]
    fn numbers_and_long_names_align() {
        assert_eq!(commas(0), "0");
        assert_eq!(commas(999), "999");
        assert_eq!(commas(-1_234_567), "-1,234,567");
        let name = "a".repeat(96);
        let row = |n: &str| vec![n.to_owned(), "1".into(), "1,000".into()];
        let text = table(["SOURCE", "CALLS", "SAVED"], &[row("ci"), row(&name)]);
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines[0], "SOURCE  CALLS  SAVED");
        assert_eq!(lines[1], "ci          1  1,000");
        assert_eq!(lines[2], name);
        assert_eq!(lines[3], "            1  1,000");
    }
}
