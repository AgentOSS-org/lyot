use std::path::Path;
use std::thread::JoinHandle;

use crate::engine::{self, Profile};
use crate::moment::{
    Key, Kit, Next, Rgb, Scene, Sheet, can_play, ease, in_home, installed_in, length, mix, whole,
};
use crate::{GUIDE, hook, skill_install};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Card,
    Setup,
    Guide,
}

#[derive(Clone, Debug)]
struct SetupState {
    detected: Vec<&'static str>,
    hook: Result<bool, String>,
    skills: Result<skill_install::Summary, String>,
    feedback: String,
}

impl SetupState {
    fn probe() -> Self {
        Self {
            detected: skill_install::detected_agents(),
            hook: hook::is_installed(),
            skills: skill_install::summary(GUIDE),
            feedback: "Nothing changes until you press 1, 2, or a.".into(),
        }
    }

    fn hook_on(&self) -> bool {
        matches!(self.hook, Ok(true))
    }

    fn skills_on(&self) -> bool {
        matches!(
            self.skills,
            Ok(skill_install::Summary::Installed | skill_install::Summary::Customized)
        )
    }

    fn toggle_hook(&mut self) {
        let want = !self.hook_on();
        match hook::set_enabled(want) {
            Ok(true) => {
                self.hook = Ok(true);
                self.feedback = "Claude Code hook enabled. Restart Claude Code to activate.".into();
            }
            Ok(false) => {
                self.hook = Ok(false);
                self.feedback = "Claude Code hook removed. Other settings kept.".into();
            }
            Err(err) => {
                self.feedback = short_line(&err, 60);
            }
        }
    }

    fn toggle_skills(&mut self) {
        let want = !matches!(self.skills, Ok(skill_install::Summary::Installed));
        match skill_install::set_enabled(want, GUIDE) {
            Ok(state) => {
                self.skills = Ok(state);
                self.feedback = if state == skill_install::Summary::Installed {
                    "Agent skills installed. Start a new session to use them.".into()
                } else {
                    "Agent skills removed. Other skills kept.".into()
                };
            }
            Err(err) => {
                self.feedback = short_line(&err, 60);
            }
        }
    }

    fn enable_all(&mut self) {
        // Recheck at keypress in case settings changed while the card was open.
        let hook_res = hook::is_installed().and_then(|installed| {
            if installed {
                Ok(true)
            } else {
                hook::set_enabled(true)
            }
        });
        let skill_res = skill_install::set_enabled(true, GUIDE);
        let mut ok_hook = false;
        let mut ok_skill = false;
        let mut problem = None;
        match hook_res {
            Ok(v) => {
                ok_hook = v;
                self.hook = Ok(v);
            }
            Err(e) => problem = Some(e),
        }
        match skill_res {
            Ok(s) => {
                ok_skill = s == skill_install::Summary::Installed;
                self.skills = Ok(s);
            }
            Err(e) => {
                if problem.is_none() {
                    problem = Some(e);
                }
            }
        }
        self.feedback = match problem {
            Some(err) => short_line(&err, 60),
            None if ok_hook && ok_skill => {
                "Hook configured. Skills installed. Start a new session.".into()
            }
            None => "Setup updated.".into(),
        };
    }
}

fn short_line(text: &str, max: usize) -> String {
    let first = text.lines().next().unwrap_or(text).trim();
    if first.chars().count() <= max {
        first.to_owned()
    } else {
        let mut out: String = first.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

// why: main prints what this returns, and an empty text means that the card itself can play here
pub(crate) fn text(
    installed_at: Option<u64>,
    save: Option<Option<&Path>>,
    force: bool,
    json: bool,
) -> Result<String, String> {
    if save.is_none() && !json && can_play() {
        return Ok(String::new());
    }
    let mut scene = Hello::new(installed_at);
    scene.finish();
    let image = save
        .map(|path| KIT.save_as(&mut scene, path, "lyot-card", force))
        .transpose()?;
    let save = image.as_deref();
    Ok(match save {
        _ if json => {
            let image = save.map(Path::to_string_lossy);
            serde_json::json!({"text": scene.words(), "image": image}).to_string()
        }
        Some(path) => format!("Saved {} (SAMPLE)", in_home(path)),
        None => scene.words(),
    })
}

/// Non-interactive output for `lyot setup`. Empty means play the interactive TUI.
pub(crate) fn setup_text(json: bool) -> Result<String, String> {
    if !json && can_play() {
        return Ok(String::new());
    }
    let state = SetupState::probe();
    let hook_status = match &state.hook {
        Ok(true) => "installed",
        Ok(false) => "absent",
        Err(_) => "blocked",
    };
    let skill_status = match &state.skills {
        Ok(s) => s.as_str(),
        Err(_) => "blocked",
    };
    if json {
        return serde_json::to_string(&serde_json::json!({
            "detected_agents": state.detected,
            "detection_basis": "configuration folders",
            "hook_configured": state.hook.as_ref().ok(),
            "skills_mode": "skill-only",
            "claude_hook": hook_status,
            "agent_skills": skill_status,
        }))
        .map_err(|_| "Unable to serialize setup status.".into());
    }
    let found = if state.detected.is_empty() {
        "none found yet".to_owned()
    } else {
        state.detected.join(", ")
    };
    let hook = if state.hook_on() {
        "configured"
    } else {
        hook_status
    };
    let next = if state.hook_on() {
        "Restart Claude Code, then run lyot stats."
    } else if state.hook.is_err() {
        "Check lyot hook status."
    } else {
        "Run lyot hook install for automatic filtering."
    };
    Ok(format!(
        "Lyot agent setup
  Detected config folders  {found}
  Claude Code hook         {hook} (live activity unverified)
  Agent skills             {skill_status} (skill-only guidance)

{next}
Use lyot try FILE to inspect field costs."
    ))
}

pub(crate) fn play(installed_at: Option<u64>) -> std::io::Result<u8> {
    KIT.play(&mut Hello::new(installed_at))
}

pub(crate) fn play_setup() -> std::io::Result<u8> {
    KIT.play(&mut Hello::new_setup())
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
    step: Step,
    started_at_setup: bool,
    setup: Option<SetupState>,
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
            step: Step::Card,
            started_at_setup: false,
            setup: None,
        }
    }

    pub fn new_setup() -> Self {
        Self {
            counting: None,
            views: Vec::new(),
            choice: 0b11,
            chosen_at: 0.0,
            came_from: 0,
            installed: String::new(),
            now: 0.0,
            skipped: 60.0,
            note: String::new(),
            is_picture: false,
            step: Step::Setup,
            started_at_setup: true,
            setup: Some(SetupState::probe()),
        }
    }

    fn ensure_setup(&mut self) -> &mut SetupState {
        self.setup.get_or_insert_with(SetupState::probe)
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

    fn draw_keys(sheet: &mut Sheet, pairs: &[(&str, &str)]) {
        let mut at = 2;
        for (key, what) in pairs {
            sheet.bold(at, 19, key, MINT);
            at += i32::try_from(key.chars().count()).unwrap_or(0) + 1;
            sheet.text(at, 19, what, CREAM);
            at += i32::try_from(what.len()).unwrap_or(0) + 2;
        }
    }

    fn draw_card(&mut self, sheet: &mut Sheet, time: f32) {
        if self.counting.as_ref().is_some_and(JoinHandle::is_finished) || time > COVERS_AT {
            self.take();
        }
        if time < COVERED_AT {
            self.draw_wall(sheet, time);
        }
        let grown = 7.5 + 3.0 * (1.0 - ease(time, COVERS_AT, COVERED_AT - COVERS_AT));
        // why: a slow glow needs few pictures a second, which an SSH line notices
        let glow = (time * 6.0).floor() / 6.0;
        Self::draw_sun(sheet, (self.disc_at(time), SUN.1), grown, glow);
        sheet.bold(2, 1, "lyot", MINT);
        sheet.text(7, 1, env!("CARGO_PKG_VERSION"), QUIET);
        sheet.bold(17, 1, "SAMPLE", CREAM);
        sheet.right(74, 1, &self.installed, QUIET);
        sheet.agentoss(CREAM, QUIET, PAPER);
        let Some(view) = self.view().cloned().filter(|_| time >= COVERED_AT - 0.3) else {
            sheet.bold(2, 16, "Three jobs failed somewhere in here.", CREAM);
            sheet.text(2, 17, "This is what your AI model has to read.", QUIET);
            return;
        };
        self.draw_result(sheet, &view);
        let said = format!("Same 3 failures. {}× fewer tokens.", Self::times(&view));
        sheet.bold(2, 16, &said, CREAM);
        sheet.text(
            2,
            17,
            "JSON, JSONL, YAML, XML, TOML, CSV · o200k_base",
            QUIET,
        );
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
            sheet.text(2, 19, &short_line(&self.note, 42), MINT);
        } else if self.is_finished() {
            Self::draw_keys(
                sheet,
                &[
                    ("1-4", "fields"),
                    ("s", "save image"),
                    ("c", "copy"),
                    ("↵", "setup"),
                ],
            );
        }
    }

    fn draw_setup(&mut self, sheet: &mut Sheet) {
        let started_at_setup = self.started_at_setup;
        let note = self.note.clone();
        let state = self.ensure_setup().clone();
        sheet.bold(2, 1, "lyot", MINT);
        sheet.text(7, 1, env!("CARGO_PKG_VERSION"), QUIET);
        let badge = if started_at_setup {
            "setup · 1 of 2"
        } else {
            "step 2 of 3 · setup"
        };
        sheet.right(74, 1, badge, QUIET);
        sheet.agentoss(CREAM, QUIET, PAPER);

        sheet.bold(2, 3, "Connect Lyot to your coding agents", CREAM);
        if state.detected.is_empty() {
            sheet.text(
                2,
                4,
                "No agent folders found yet. You can still pre-install both.",
                QUIET,
            );
        } else {
            let line = format!("Detected folders: {}", state.detected.join(", "));
            sheet.text(2, 4, &short_line(&line, 70), MINT);
        }

        // Option 1: Claude Code hook
        let (h_box, h_ink, h_label) = match &state.hook {
            Ok(true) => ("[✓]", MINT, "configured"),
            Ok(false) => ("[ ]", QUIET, "off"),
            Err(_) => ("[!]", CREAM, "check settings.json"),
        };
        sheet.bold(2, 6, "1", MINT);
        sheet.bold(5, 6, h_box, h_ink);
        sheet.bold(10, 6, "Claude Code hook", CREAM);
        sheet.text(30, 6, h_label, h_ink);
        sheet.text(
            10,
            7,
            if state.hook_on() {
                "Policy kept. Check threshold and cache with lyot hook status."
            } else {
                "Default: 2,500+ tokens, raw input cached locally for 1h."
            },
            QUIET,
        );
        sheet.text(
            10,
            8,
            "Updates ~/.claude/settings.json. Restart Claude Code.",
            QUIET,
        );

        // Option 2: Agent skills
        let (s_box, s_ink, s_label) = match &state.skills {
            Ok(skill_install::Summary::Installed) => ("[✓]", MINT, "installed"),
            Ok(skill_install::Summary::Outdated) => ("[~]", CREAM, "update available"),
            Ok(skill_install::Summary::Customized) => ("[~]", CREAM, "customized (kept)"),
            Ok(skill_install::Summary::Absent) => ("[ ]", QUIET, "off"),
            Ok(skill_install::Summary::Blocked) | Err(_) => ("[!]", CREAM, "blocked path"),
        };
        sheet.bold(2, 10, "2", MINT);
        sheet.bold(5, 10, s_box, s_ink);
        sheet.bold(10, 10, "Agent skills", CREAM);
        sheet.text(30, 10, s_label, s_ink);
        sheet.text(
            10,
            11,
            "Skill-only guidance for Claude, Codex, Cursor and others",
            QUIET,
        );
        sheet.text(
            10,
            12,
            "Writes to ~/.claude & ~/.agents; never overwrites edits",
            QUIET,
        );

        sheet.bold(2, 14, "a", MINT);
        sheet.text(5, 14, "Enable both and keep configured hook policy", CREAM);

        let status_line = if !note.is_empty() {
            short_line(&note, 62)
        } else {
            short_line(&state.feedback, 62)
        };
        sheet.text(2, 16, &status_line, MINT);
        sheet.text(2, 17, "Re-run anytime: lyot setup", QUIET);

        if started_at_setup {
            Self::draw_keys(
                sheet,
                &[
                    ("1-2", "toggle"),
                    ("a", "all"),
                    ("↵", "how to use"),
                    ("q", "done"),
                ],
            );
        } else {
            Self::draw_keys(
                sheet,
                &[
                    ("1-2", "toggle"),
                    ("a", "all"),
                    ("←", "back"),
                    ("↵", "next"),
                    ("q", "quit"),
                ],
            );
        }
    }

    fn draw_guide(&mut self, sheet: &mut Sheet) {
        let started_at_setup = self.started_at_setup;
        let note = self.note.clone();
        let state = self.ensure_setup().clone();
        sheet.bold(2, 1, "lyot", MINT);
        sheet.text(7, 1, env!("CARGO_PKG_VERSION"), QUIET);
        let badge = if started_at_setup {
            "how to use · 2 of 2"
        } else {
            "step 3 of 3 · how to use"
        };
        sheet.right(74, 1, badge, QUIET);
        sheet.agentoss(CREAM, QUIET, PAPER);

        sheet.bold(2, 3, "Four commands that save tokens right away", CREAM);

        sheet.bold(2, 5, "1", MINT);
        sheet.bold(5, 5, "Inspect", CREAM);
        sheet.text(15, 5, "gh api repos/cli/cli/actions/runs | lyot try", MINT);
        sheet.text(
            15,
            6,
            "Shows token cost per field, never prints values",
            QUIET,
        );

        sheet.bold(2, 8, "2", MINT);
        sheet.bold(5, 8, "Filter", CREAM);
        sheet.text(15, 8, "lyot --keep id,status report.csv", MINT);
        sheet.text(
            15,
            9,
            "One syntax for JSON, JSONL, YAML, XML, TOML, CSV",
            QUIET,
        );

        sheet.bold(2, 11, "3", MINT);
        sheet.bold(5, 11, "Save", CREAM);
        sheet.text(
            15,
            11,
            "lyot --rows /items --keep name --save pods p.yaml",
            MINT,
        );
        sheet.text(15, 12, "Reuse anytime: lyot pods < p.yaml", QUIET);

        sheet.bold(2, 14, "4", MINT);
        sheet.bold(5, 14, "Prove", CREAM);
        sheet.text(15, 14, "lyot stats --save", MINT);
        sheet.text(15, 15, "Lifetime totals + shareable PNG proof card", QUIET);

        let summary = match (state.hook_on(), state.skills_on()) {
            (true, true) => "✓ Claude Code hook configured  ·  ✓ Agent skills installed",
            (true, false) => "✓ Claude Code hook configured  ·  lyot skill install for more",
            (false, true) => "✓ Agent skills installed  ·  lyot hook install for Claude",
            (false, false) => "Run lyot setup anytime to connect Claude Code & skills",
        };
        let summary_ink = if state.hook_on() || state.skills_on() {
            MINT
        } else {
            QUIET
        };
        let line17 = if !note.is_empty() {
            short_line(&note, 62)
        } else {
            summary.to_owned()
        };
        sheet.text(2, 17, &line17, summary_ink);

        Self::draw_keys(sheet, &[("←", "setup"), ("↵", "finish")]);
        sheet.text(25, 19, "lyot --help", QUIET);
    }
}

impl Scene for Hello {
    fn draw(&mut self, seconds: f32) -> Sheet {
        self.now = seconds;
        let time = self.time();
        let mut sheet = Sheet::new(PAPER);
        if self.is_picture || self.step == Step::Card {
            self.draw_card(&mut sheet, time);
        } else if self.step == Step::Setup {
            self.draw_setup(&mut sheet);
        } else {
            self.draw_guide(&mut sheet);
        }
        sheet
    }

    fn press(&mut self, key: Key) -> Next {
        self.note.clear();
        match (self.step, key) {
            (_, Key::Char('q')) => return Next::Leave(0),
            (Step::Card, Key::Char(ch @ '1'..='4')) => {
                let field = usize::try_from(u32::from(ch) - u32::from('1')).unwrap_or(0);
                let choice = self.choice ^ 1 << field;
                if choice != 0 {
                    self.came_from = self.view().map_or(0, |v| v.after);
                    self.choice = choice;
                    self.chosen_at = self.time();
                }
            }
            (Step::Card, Key::Enter | Key::Right) => {
                self.ensure_setup();
                self.step = Step::Setup;
            }
            (Step::Setup, Key::Char('1')) => {
                self.ensure_setup().toggle_hook();
            }
            (Step::Setup, Key::Char('2')) => {
                self.ensure_setup().toggle_skills();
            }
            (Step::Setup, Key::Char('a')) => {
                self.ensure_setup().enable_all();
            }
            (Step::Setup, Key::Left | Key::Back) if !self.started_at_setup => {
                self.step = Step::Card;
            }
            (Step::Setup, Key::Enter | Key::Right) => {
                self.step = Step::Guide;
            }
            (Step::Guide, Key::Left | Key::Back) => {
                self.step = Step::Setup;
            }
            (Step::Guide, Key::Enter) => return Next::Leave(0),
            _ => {}
        }
        Next::Stay
    }

    fn finish(&mut self) {
        self.take();
        self.skipped = 60.0;
    }

    fn is_finished(&self) -> bool {
        self.step != Step::Card || (self.counting.is_none() && self.time() > COVERED_AT + 0.5)
    }

    fn note(&mut self, text: String) {
        self.note = text;
    }

    fn picture(&mut self) -> Sheet {
        if self.views.is_empty() && self.counting.is_none() {
            self.views = views().unwrap_or_default();
        }
        let saved_step = self.step;
        let saved_skip = self.skipped;
        self.step = Step::Card;
        self.skipped = 60.0;
        self.is_picture = true;
        let sheet = self.draw(self.now);
        self.is_picture = false;
        self.step = saved_step;
        self.skipped = saved_skip;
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
            "SAMPLE · 🌕🌖🌗🌘🌑 {} → {} tokens\nLyot kept the 3 failures in its sample build report and dropped the rest. {}× less for an AI model to read.\n{end}",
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
    fn enable_both_preserves_custom_policy() {
        // Run the real key handler in a separate process with its own HOME.
        if std::env::var_os("LYOT_TEST_SETUP_KEY").is_none() {
            let root = tempfile::tempdir().unwrap();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "hello::tests::enable_both_preserves_custom_policy",
                ])
                .env("LYOT_TEST_SETUP_KEY", "1")
                // These name the real settings of whoever runs the test.
                .env_remove("CLAUDE_CONFIG_DIR")
                .env_remove("CODEX_HOME")
                .env("HOME", root.path())
                .env("USERPROFILE", root.path())
                .current_dir(root.path())
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        std::fs::create_dir(".claude").unwrap();
        let settings = ".claude/settings.json";
        let original = r#"{"hooks":{"PostToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"lyot hook claude --min-tokens 8000 --cache-hours 0"}]}]}}"#;
        std::fs::write(settings, original).unwrap();
        assert!(hook::is_installed().unwrap());
        for mut screen in [Hello::new_setup(), Hello::new(None)] {
            screen.finish();
            if screen.step == Step::Card {
                screen.press(Key::Enter);
            }
            screen.press(Key::Char('a'));
            assert!(screen.ensure_setup().skills_on());
            assert_eq!(std::fs::read_to_string(settings).unwrap(), original);
        }
        let text = setup_text(false).unwrap();
        assert!(
            text.contains("configured") && text.contains("skill-only") && text.contains("Detected")
        );
        assert!(!text.contains("lyot hook install"));
    }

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
        assert!(hello.words().contains("SAMPLE"));
        assert!(hello.picture().labels().contains("SAMPLE"));
        hello.press(Key::Char('3'));
        assert!(hello.words().contains("→ 41 tokens"));
        for key in ['3', '2', '1'] {
            hello.press(Key::Char(key));
        }
        assert_eq!(hello.choice, 1, "the last field stays");
        assert!(matches!(hello.press(Key::Enter), Next::Stay));
        assert_eq!(hello.step, Step::Setup);
        assert!(matches!(hello.press(Key::Enter), Next::Stay));
        assert_eq!(hello.step, Step::Guide);
        assert!(matches!(hello.press(Key::Enter), Next::Leave(0)));
        Ok(())
    }

    #[test]
    fn all_three_onboarding_screens_render_clean_pngs() -> Result<(), String> {
        let mut hello = Hello::new(None);
        hello.finish();
        hello.setup = Some(SetupState {
            detected: vec!["Claude Code", "Codex", "Gemini/Antigravity"],
            hook: Ok(true),
            skills: Ok(skill_install::Summary::Installed),
            feedback: "Hook configured. Skills installed. Start a new session.".into(),
        });
        let dir = std::env::var_os("LYOT_TUI_SNAPSHOT_DIR").map(std::path::PathBuf::from);
        for (name, step) in [
            ("step1-card.png", Step::Card),
            ("step2-setup.png", Step::Setup),
            ("step3-guide.png", Step::Guide),
        ] {
            hello.step = step;
            let sheet = hello.draw(10.0);
            let png = sheet.png(KIT.font).map_err(|e| e.to_string())?;
            assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
            if let Some(ref out) = dir {
                std::fs::write(out.join(name), &png).map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }
}
