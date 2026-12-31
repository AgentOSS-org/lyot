//! Shareable PNG proof card for `lyot stats --save [FILE]`.
//! Draws real local token savings with zero source names, paths, or payload values.
use crate::{
    moment::{Key, Kit, Next, Rgb, Scene, Sheet, in_home, mix},
    terminal, usage,
};
use lyot::store::{FormatTally, Recap, Tally};
use std::path::Path;

const KIT: Kit = Kit {
    product: "lyot",
    font: include_bytes!("../assets/card-font.bin"),
};

const PAPER: Rgb = [10, 35, 30];
const CREAM: Rgb = [255, 251, 234];
const QUIET: Rgb = [144, 177, 164];
const MINT: Rgb = [131, 247, 179];

pub(crate) fn save(
    recap: &Recap,
    path: Option<&Path>,
    force: bool,
    machine: bool,
) -> Result<String, String> {
    let mut card = StatsCard {
        recap: recap.clone(),
    };
    let path = KIT.save_as(&mut card, path, "lyot-stats", force)?;
    if machine {
        let mut result = usage::summary(recap);
        result["image"] = serde_json::json!(path.to_string_lossy());
        crate::encoded(&result, true)
    } else {
        Ok(format!(
            "Saved {} ({})",
            in_home(&path),
            terminal::headline(recap.all, false)
        ))
    }
}

fn compact_num(n: i64) -> String {
    let abs = n.unsigned_abs();
    let sign = if n < 0 { "-" } else { "" };
    if abs >= 1_000_000_000 {
        format!(
            "{sign}{}.{}B",
            abs / 1_000_000_000,
            (abs / 100_000_000) % 10
        )
    } else if abs >= 10_000_000 {
        format!("{sign}{}.{}M", abs / 1_000_000, (abs / 100_000) % 10)
    } else if abs >= 100_000 {
        format!("{sign}{}k", abs / 1_000)
    } else if abs >= 10_000 {
        format!("{sign}{}.{}k", abs / 1_000, (abs / 100) % 10)
    } else {
        terminal::commas(n)
    }
}

fn hero_number(n: i64) -> String {
    terminal::commas(n.saturating_abs())
}

struct StatsCard {
    recap: Recap,
}

impl StatsCard {
    fn draw_bar(sheet: &mut Sheet, row: i32, label: &str, value: i64, largest: i64, ink: Rgb) {
        sheet.text(2, row, label, QUIET);
        let max_dots: i32 = 44;
        let width = if value <= 0 || largest <= 0 {
            0
        } else {
            let scaled = (i128::from(value) * i128::from(max_dots) + i128::from(largest) / 2)
                / i128::from(largest);
            i32::try_from(scaled.clamp(1, i128::from(max_dots))).unwrap_or(1)
        };
        if width > 0 {
            sheet.block(12, row * 2, width, 2, ink);
        }
        let num = terminal::commas(value);
        sheet.right(74, row, &num, if ink == MINT { MINT } else { CREAM });
    }

    fn draw_window(sheet: &mut Sheet, row: i32, label: &str, t: Tally) {
        sheet.text(2, row, label, QUIET);
        let calls = terminal::commas(t.calls);
        let saved = terminal::commas(t.net());
        let less = usage::reduction(t.input, t.delivered());
        sheet.right(26, row, &calls, CREAM);
        sheet.right(48, row, &saved, MINT);
        sheet.right(60, row, &less, CREAM);
    }

    fn format_strip(formats: &[FormatTally]) -> String {
        let mut out = String::new();
        for f in formats {
            let piece = format!("{} {}", f.format, compact_num(f.tally().saved()));
            let next_len = if out.is_empty() {
                piece.len()
            } else {
                out.len() + 3 + piece.len()
            };
            if next_len > 58 {
                break;
            }
            if !out.is_empty() {
                out.push_str(" · ");
            }
            out.push_str(&piece);
        }
        out
    }
}

impl Scene for StatsCard {
    fn draw(&mut self, _seconds: f32) -> Sheet {
        let mut sheet = Sheet::new(PAPER);
        sheet.bold(2, 1, "lyot", MINT);
        sheet.text(7, 1, env!("CARGO_PKG_VERSION"), QUIET);
        sheet.right(74, 1, "all time · observed reads only", QUIET);

        let all = self.recap.all;
        let saved = all.net();
        let hero = hero_number(saved);
        if hero.len() <= 10 {
            sheet.big(2, 6, &hero, MINT);
        } else {
            sheet.bold(2, 5, &hero, MINT);
        }
        let subtitle = if all.calls == 0 && all.recovery_reads == 0 {
            "no filtered calls recorded yet".to_owned()
        } else {
            terminal::headline(all, false)
        };
        sheet.bold(2, 7, &subtitle, CREAM);
        let largest = all.input.max(all.output).max(all.recovered_tokens);
        Self::draw_bar(
            &mut sheet,
            9,
            "original",
            all.input,
            largest,
            mix(PAPER, QUIET, 0.72),
        );
        Self::draw_bar(&mut sheet, 10, "filtered", all.output, largest, MINT);

        Self::draw_bar(
            &mut sheet,
            11,
            "recovered",
            all.recovered_tokens,
            largest,
            CREAM,
        );
        sheet.text(2, 12, "PERIOD", QUIET);
        sheet.right(26, 12, "CALLS", QUIET);
        sheet.right(48, 12, "NET SAVED", QUIET);
        sheet.right(60, 12, "NET %", QUIET);
        Self::draw_window(&mut sheet, 13, "today (UTC)", self.recap.today);
        Self::draw_window(&mut sheet, 14, "last 7 days", self.recap.week);
        Self::draw_window(&mut sheet, 15, "all time", self.recap.all);

        sheet.text(
            2,
            16,
            &format!(
                "Gross cuts {} · {} recovery reads",
                terminal::commas(all.saved()),
                terminal::commas(all.recovery_reads)
            ),
            QUIET,
        );
        let strip = Self::format_strip(&self.recap.formats);
        if !strip.is_empty() {
            sheet.text(2, 17, &format!("Gross · {strip}"), QUIET);
        }

        sheet.bold(2, 19, "lyot.dev", MINT);
        sheet.agentoss(CREAM, QUIET, PAPER);
        sheet
    }

    fn press(&mut self, _key: Key) -> Next {
        Next::Leave(0)
    }

    fn finish(&mut self) {}

    fn is_finished(&self) -> bool {
        true
    }

    fn note(&mut self, _text: String) {}

    fn picture(&mut self) -> Sheet {
        self.draw(0.0)
    }

    fn words(&self) -> String {
        terminal::headline(self.recap.all, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn growth_is_visible_in_the_png() {
        let all = Tally {
            calls: 1,
            input: 6,
            output: 12,
            ..Tally::default()
        };
        let labels = StatsCard {
            recap: Recap {
                all,
                ..Recap::default()
            },
        }
        .picture()
        .labels();
        assert_eq!(hero_number(-6), "6");
        assert!(labels.contains("+6 more tokens") && labels.contains("-100.0%"));
        assert!(!labels.contains("less"));
    }

    #[test]
    fn saves_a_valid_png_proof_card() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("savings.png");
        let recap = Recap {
            today: Tally {
                calls: 12,
                input: 120_000,
                output: 3_600,
                ..Tally::default()
            },
            week: Tally {
                calls: 48,
                input: 480_000,
                output: 14_400,
                ..Tally::default()
            },
            all: Tally {
                calls: 85,
                input: 920_000,
                output: 24_800,
                ..Tally::default()
            },
            formats: vec![
                FormatTally {
                    format: "JSON".into(),
                    calls: 50,
                    input: 600_000,
                    output: 15_000,
                },
                FormatTally {
                    format: "XML".into(),
                    calls: 20,
                    input: 200_000,
                    output: 6_000,
                },
                FormatTally {
                    format: "YAML".into(),
                    calls: 15,
                    input: 120_000,
                    output: 3_800,
                },
            ],
        };
        let msg = save(&recap, Some(&out), false, false).unwrap();
        assert!(msg.contains("895,200 tokens saved net"), "{msg}");
        let bytes = std::fs::read(&out).unwrap();
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        assert!(bytes.len() > 2_000);
    }
}
