//! Keep the offline sample and explicit image export for callers of older releases.
use crate::{
    moment::{Sheet, in_home},
    terminal,
};
use std::path::Path;

pub fn text(save: Option<Option<&Path>>, force: bool, json: bool) -> Result<String, String> {
    let (_, output) = terminal::report()?;
    let before = terminal::commas(i64::try_from(output.input_tokens).unwrap_or_default());
    let after = terminal::commas(i64::try_from(output.output_tokens).unwrap_or_default());
    let times = output.input_tokens / output.output_tokens.max(1);
    let text = format!(
        "SAMPLE · {before} → {after} tokens\nLyot kept all 3 failures in the build report. {times}× less to read.\nRun lyot setup to connect an agent."
    );
    let image = save
        .map(|path| {
            let (paper, cream, quiet, mint) = (
                [10, 35, 30],
                [255, 251, 234],
                [144, 177, 164],
                [131, 247, 179],
            );
            let mut sheet = Sheet::new(paper);
            sheet.bold(2, 1, "lyot", mint);
            sheet.bold(17, 1, "SAMPLE", cream);
            sheet.big(2, 6, &before, quiet);
            sheet.text(31, 4, "→", quiet);
            sheet.big(34, 6, &after, mint);
            sheet.text(2, 7, "tokens before", quiet);
            sheet.text(34, 7, "after Lyot", mint);
            for (row, part) in (9..14).zip(output.text.chars().collect::<Vec<_>>().chunks(66)) {
                sheet.text(2, row, &part.iter().collect::<String>(), cream);
            }
            sheet.bold(
                2,
                16,
                &format!("Same 3 failures. {times}× fewer tokens."),
                cream,
            );
            sheet.bold(2, 19, "lyot.dev", mint);
            sheet.agentoss(cream, quiet, paper);
            sheet.save_as(path, "lyot-card", force)
        })
        .transpose()?;
    Ok(match image {
        _ if json => serde_json::json!({"text":text,"image":image}).to_string(),
        Some(path) => format!("Saved {} (SAMPLE)", in_home(&path)),
        None => text,
    })
}

#[cfg(test)]
#[test]
fn sample_shows_the_engine_counts() -> Result<(), String> {
    let sample = text(None, false, false)?;
    assert!(sample.contains("8,826 → 30 tokens") && sample.contains("294× less"));
    Ok(())
}
