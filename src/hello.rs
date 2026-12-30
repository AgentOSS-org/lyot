use std::path::Path;
use std::thread::JoinHandle;

use crate::engine::{self, Profile};
use crate::moment::{
    Key, Kit, Next, Rgb, Scene, Sheet, can_play, ease, in_home, installed_in, length, mix, whole,
};

const KIT: Kit = Kit {
    product: "lyot",
    font: include_bytes!("../assets/card-font.bin"),
};

const REPORT: &str = include_str!("../examples/build-report.json");
const PAPER: Rgb = [10, 35, 30];
const CREAM: Rgb = [255, 251, 234];
const QUIET: Rgb = [144, 177, 164];
const MINT: Rgb = [131, 247, 179];
const FIELDS: [&str; 4] = ["job", "error", "run", "status"];
const SUN: (f32, f32) = (63.0, 15.5);
const COVERS_AT: f32 = 2.0;
const COVERED_AT: f32 = 3.2;

// why: main prints what this returns, and an empty text means that the card itself can play here
pub(crate) fn text(
    installed_at: Option<u64>,
    save: Option<&Path>,
    json: bool,
) -> Result<String, String> {
    if save.is_none() && !json && can_play() {
        return Ok(String::new());
    }
    let mut scene = Hello::new(installed_at);
    scene.finish();
    if let Some(path) = save {
        KIT.save_as(&mut scene, path)
            .map_err(|_| "Unable to save the card. Check the folder and its permissions.")?;
    }
    Ok(match save {
        _ if json => {
            let image = save.map(Path::to_string_lossy);
            serde_json::json!({"text": scene.words(), "image": image}).to_string()
        }
        Some(path) => format!("Saved {}", in_home(path)),
        None => scene.words(),
    })
}

pub(crate) fn play(installed_at: Option<u64>) -> std::io::Result<u8> {
    KIT.play(&mut Hello::new(installed_at))
}

#[derive(Clone)]
struct View {
    before: usize,
    after: usize,
    text: String,
}

// why: every number on the card comes from the engine that people run, for each choice of fields
fn views() -> Result<Vec<View>, String> {
    (0..1 << FIELDS.len())
        .map(|choice: usize| {
            let keep = FIELDS
                .iter()
                .enumerate()
                .filter(|(i, _)| choice >> i & 1 == 1)
                .map(|(_, name)| (*name).to_owned())
                .collect();
            let profile = Profile {
                format: "table".into(),
                rows: "/failures".into(),
                keep,
                ..Profile::default()
            };
            // why: without a field there is nothing to show, and the card never offers it
            let input = if choice == 0 { "[]" } else { REPORT };
            let profile = if choice == 0 {
                Profile::default()
            } else {
                profile
            };
            engine::render(input, &profile).map(|out| View {
                before: out.input_tokens,
                after: out.output_tokens,
                text: out.text,
            })
        })
        .collect()
}

fn number(n: usize) -> String {
    if n < 1_000 {
        n.to_string()
    } else {
        format!("{},{:03}", n / 1_000, n % 1_000)
    }
}

pub(crate) struct Hello {
    counting: Option<JoinHandle<Result<Vec<View>, String>>>,
    views: Vec<View>,
    choice: usize,
    chosen_at: f32,
    came_from: usize,
    installed: String,
    now: f32,
    skipped: f32,
    note: String,
    is_picture: bool,
}

impl Hello {
    pub fn new(installed_at: Option<u64>) -> Self {
        Self {
            counting: Some(std::thread::spawn(views)),
            views: Vec::new(),
            choice: 0b11,
            chosen_at: 0.0,
            came_from: 0,
            installed: installed_in(installed_at),
            now: 0.0,
            skipped: 0.0,
            note: String::new(),
            is_picture: false,
        }
    }

    fn take(&mut self) {
        if let Some(counting) = self.counting.take() {
            self.views = counting
                .join()
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default();
        }
    }

    fn view(&self) -> Option<&View> {
        self.views.get(self.choice)
    }

    fn time(&self) -> f32 {
        self.now + self.skipped
    }

    fn times(view: &View) -> usize {
        view.before / view.after.max(1)
    }

    fn draw_sun(sheet: &mut Sheet, (x, y): (f32, f32), size: f32, time: f32) {
        let room = (whole(x) - 14, whole(y) - 13, whole(x) + 14, whole(y) + 13);
        for py in room.1.max(4)..=room.3.min(29) {
            for px in room.0..=room.2 {
                let (dx, dy) = (
                    f32::from(i16::try_from(px).unwrap_or(0)) - x,
                    f32::from(i16::try_from(py).unwrap_or(0)) - y,
                );
                let far = length(dx, dy) - size;
                let ray = (dy.atan2(dx) * 6.0 + time * 0.5).sin() * 0.5
                    + (dy.atan2(dx) * 10.0 - time * 0.3).sin() * 0.5;
                let glow = (-far.max(0.0) / (2.0 + 0.9 * ray)).exp();
                if far > -0.5 && glow > 0.03 {
                    sheet.dot(px, py, MINT, glow);
                }
            }
        }
        sheet.disc(x, y, size, [3, 14, 12], 1.0);
    }

    // why: the wall of text is the real report, and the bright lines are the ones that stay
    fn draw_wall(&self, sheet: &mut Sheet, time: f32) {
        let lines: Vec<&str> = REPORT.lines().collect();
        let first = usize::try_from(whole(time.min(COVERS_AT) * 190.0)).unwrap_or(0);
        let edge = whole(self.disc_at(time));
        for column in 0..3_usize {
            for row in 0..13_usize {
                let line = lines[(first + column * 13 + row) % lines.len()].trim_start();
                let is_kept = line.contains("\"job\"") || line.contains("\"error\"");
                let ink = if is_kept {
                    MINT
                } else {
                    mix(PAPER, QUIET, 0.62)
                };
                let x = 2 + i32::try_from(column * 25).unwrap_or(0);
                for (x, ch) in (x..x + 24).zip(line.chars()) {
                    if x > edge && ch != ' ' {
                        let row = 2 + i32::try_from(row).unwrap_or(0);
                        sheet.text(x, row, ch.encode_utf8(&mut [0; 4]), ink);
                    }
                }
            }
        }
    }

    fn disc_at(&self, time: f32) -> f32 {
        -14.0 + (SUN.0 + 14.0) * ease(time, COVERS_AT, COVERED_AT - COVERS_AT)
    }

    #[expect(clippy::cast_precision_loss, reason = "the count only runs to its end")]
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn draw_result(&self, sheet: &mut Sheet, view: &View) {
        let from = match self.came_from {
            0 => view.before,
            n => n,
        } as f32;
        let run = ease(self.time(), self.chosen_at.max(COVERED_AT - 0.3), 0.7);
        let shown = (from + (view.after as f32 - from) * run).round() as usize;
        sheet.big(2, 6, &number(view.before), mix(PAPER, QUIET, 0.8));
        sheet.text(31, 4, "→", QUIET);
        sheet.big(34, 6, &number(shown), MINT);
        sheet.text(2, 7, "tokens before", QUIET);
        sheet.text(34, 7, "after Lyot", MINT);
        let long = 46_usize;
        let text: Vec<char> = view.text.trim().chars().collect();
        for (row, part) in (9..14).zip(text.chunks(long)) {
            sheet.text(2, row, &part.iter().collect::<String>(), CREAM);
        }
    }
}

impl Scene for Hello {
    fn draw(&mut self, seconds: f32) -> Sheet {
        self.now = seconds;
        let time = self.time();
        if self.counting.as_ref().is_some_and(JoinHandle::is_finished) || time > COVERS_AT {
            self.take();
        }
        let mut sheet = Sheet::new(PAPER);
        if time < COVERED_AT {
            self.draw_wall(&mut sheet, time);
        }
        let grown = 7.5 + 3.0 * (1.0 - ease(time, COVERS_AT, COVERED_AT - COVERS_AT));
        // why: a slow glow needs few pictures a second, which an SSH line notices
        let glow = (time * 6.0).floor() / 6.0;
        Self::draw_sun(&mut sheet, (self.disc_at(time), SUN.1), grown, glow);
        sheet.bold(2, 1, "lyot", MINT);
        sheet.text(7, 1, env!("CARGO_PKG_VERSION"), QUIET);
        sheet.right(74, 1, &self.installed, QUIET);
        sheet.agentoss(CREAM, QUIET, PAPER);
        let Some(view) = self.view().cloned().filter(|_| time >= COVERED_AT - 0.3) else {
            sheet.bold(2, 16, "Three jobs failed somewhere in here.", CREAM);
            sheet.text(2, 17, "This is what your AI model has to read.", QUIET);
            return sheet;
        };
        self.draw_result(&mut sheet, &view);
        let said = format!("Same 3 failures. {}× fewer tokens.", Self::times(&view));
        sheet.bold(2, 16, &said, CREAM);
        sheet.text(2, 17, "Lyot's sample build report, o200k_base", QUIET);
        let mut at = 2;
        for (i, field) in FIELDS.iter().enumerate() {
            let is_on = self.choice >> i & 1 == 1;
            if self.is_picture && !is_on {
                continue;
            }
            let (key, ink) = if is_on { (MINT, CREAM) } else { (QUIET, QUIET) };
            if !self.is_picture {
                sheet.bold(at, 18, &(i + 1).to_string(), key);
                at += 2;
            }
            sheet.text(at, 18, field, ink);
            at += i32::try_from(field.len()).unwrap_or(0) + 3;
        }
        if self.is_picture {
            sheet.bold(2, 19, "lyot.dev", MINT);
        } else if !self.note.is_empty() {
            sheet.text(2, 19, &self.note, MINT);
        } else if self.is_finished() {
            let mut at = 2;
            for (key, what) in [
                ("1-4", "fields"),
                ("s", "save image"),
                ("c", "copy"),
                ("↵", "done"),
            ] {
                sheet.bold(at, 19, key, MINT);
                at += i32::try_from(key.chars().count()).unwrap_or(0) + 1;
                sheet.text(at, 19, what, CREAM);
                at += i32::try_from(what.len()).unwrap_or(0) + 3;
            }
        }
        sheet
    }

    fn press(&mut self, key: Key) -> Next {
        self.note.clear();
        match key {
            Key::Char(ch @ '1'..='4') => {
                let field = usize::try_from(u32::from(ch) - u32::from('1')).unwrap_or(0);
                let choice = self.choice ^ 1 << field;
                if choice != 0 {
                    self.came_from = self.view().map_or(0, |v| v.after);
                    self.choice = choice;
                    self.chosen_at = self.time();
                }
            }
            Key::Enter | Key::Char('q') => return Next::Leave(0),
            _ => {}
        }
        Next::Stay
    }

    fn finish(&mut self) {
        self.take();
        self.skipped = 60.0;
    }

    fn is_finished(&self) -> bool {
        self.counting.is_none() && self.time() > COVERED_AT + 0.5
    }

    fn note(&mut self, text: String) {
        self.note = text;
    }

    fn picture(&mut self) -> Sheet {
        self.is_picture = true;
        let sheet = self.draw(self.now);
        self.is_picture = false;
        sheet
    }

    fn words(&self) -> String {
        let end = "lyot.dev · Powered by AgentOSS";
        let ready;
        let view = match self.view() {
            Some(view) => view,
            None => match views().ok().and_then(|v| v.get(self.choice).cloned()) {
                Some(view) => {
                    ready = view;
                    &ready
                }
                None => return end.into(),
            },
        };
        format!(
            "🌕🌖🌗🌘🌑 {} → {} tokens\nLyot kept the 3 failures in its sample build report and dropped the rest. {}× less for an AI model to read.\n{end}",
            number(view.before),
            number(view.after),
            Self::times(view)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_shows_what_the_engine_counts() -> Result<(), String> {
        let views = views()?;
        assert_eq!((views[0b11].before, views[0b11].after), (8826, 30));
        assert_eq!(views[0b111].after, 41);
        for view in &views[1..] {
            assert!(view.text.len() <= 5 * 46, "{}", view.text);
        }
        let mut hello = Hello::new(None);
        hello.finish();
        assert!(hello.words().contains("8,826 → 30 tokens"));
        assert!(hello.words().contains("294× less"));
        hello.press(Key::Char('3'));
        assert!(hello.words().contains("→ 41 tokens"));
        for key in ['3', '2', '1'] {
            hello.press(Key::Char(key));
        }
        assert_eq!(hello.choice, 1, "the last field stays");
        Ok(())
    }
}
