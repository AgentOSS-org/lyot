//! Host-side display and on-demand discovery. Neither action launches a producer.
use super::{Cli, Store, encoded, engine, json, read_input};
use std::fmt::Write;

pub fn present(opts: &Cli, db: &Store, source: &str, introduce: bool) -> Result<String, String> {
    let snapshot = db.snapshot(source)?;
    let stamp = snapshot.stamp();
    let profile = snapshot.profile.map(|n| n.profile).unwrap_or_default();
    let input = read_input()?;
    let (out, introduced) = engine::present_as(
        &input,
        &profile,
        snapshot.guard.as_ref().map(|g| &g.shape),
        introduce,
        opts.input.unwrap_or_default(),
    )
    .map_err(|e| engine::drifted(e, source))?;
    // An unattended host must opt into payload retention independently.
    let entry = db.record_checked(
        source,
        &input,
        &out,
        &profile,
        Some(opts.cache_hours.unwrap_or(0)),
        stamp,
    )?;
    if opts.json {
        encoded(
            &json!({"text":out.text,"introduced":introduced,"source":source,
            "run":entry.id,"cached":entry.cached,"format":out.format,"omitted":out.omitted.len(),
            "tokenizer":profile.tokenizer,"input_tokens":out.input_tokens,"output_tokens":out.output_tokens}),
            true,
        )
    } else {
        Ok(out.text)
    }
}

pub fn more(db: &Store, id: Option<&str>, machine: bool) -> Result<String, String> {
    if let Some(id) = id {
        let saved = db.get(id, false)?;
        let paths = &saved.output.omitted;
        // Never dump a document-sized key into the agent context.
        let sample: Vec<_> = paths
            .iter()
            .filter(|path| path.len() <= 120)
            .take(8)
            .collect();
        if machine {
            return encoded(
                &json!({"run":id,"source":saved.entry.source,"omitted":paths.len(),"paths":sample}),
                true,
            );
        }
        return Ok(format!(
            "{} · {} omitted paths · showing {}\n{}\nRead a value: lyot show {id} --field /exact/pointer\nFor authorized changes: lyot add SOURCE FIELD --agent NAME --reason WHY",
            saved.entry.source,
            paths.len(),
            sample.len(),
            encoded(&sample, true)?
        ));
    }
    let recent = db.list(None, None, 5)?;
    if machine {
        return encoded(&recent, true);
    }
    if recent.is_empty() {
        return Ok(
            "No recent runs in this workspace. Use lyot skill --full to set up a view.".into(),
        );
    }
    let mut text = String::new();
    for e in &recent {
        let state = if e.cached { "cached" } else { "metadata only" };
        let _ = writeln!(
            text,
            "{} {} {}→{} {state}",
            e.id, e.source, e.input_tokens, e.output_tokens
        );
    }
    if recent.iter().any(|e| e.cached) {
        text.push_str("Inspect omissions: lyot more ID\n");
    }
    text.push_str("Check selection: lyot profile show SOURCE\nFor authorized changes: lyot add SOURCE FIELD --agent NAME --reason WHY\nDo not repeat consuming calls.");
    Ok(text)
}
