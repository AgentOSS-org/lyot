//! All views share the same terminal guard. Nothing in a frame goes to scrollback.
use super::{Cli, Link, Options, Plan, Settings};
use crate::tui::{
    Editor, Frame, Ink, Key, Line, SPINNER, Screen, Size, clip, mark, pad, password_in, width, wrap,
};
use std::{env, io};

const ONE: &str = "Set up · 1 of 2";
const TWO: &str = "Set up · 2 of 2";
const KEYS: &str = "↑↓ move   ↵ select   Esc back   Ctrl+C quit";
const LABELS: [&str; 3] = ["Min tokens", "Cache hours", "Workspace"];
const HINTS: [&str; 3] = [
    "Shorten tool results at or above this many tokens.",
    "Keep originals for 0–720 hours. Use 0 to disable caching.",
    "Keep history and filters separate under this name.",
];
const VARS: [&str; 3] = ["LYOT_HOOK_MIN_TOKENS", "LYOT_CACHE_HOURS", "LYOT_WORKSPACE"];

fn moved(key: Key, at: usize, count: usize) -> usize {
    match key {
        Key::Down | Key::Char('j') => (at + 1) % count,
        Key::Up | Key::Char('k') => (at + count - 1) % count,
        Key::Home => 0,
        Key::End => count - 1,
        _ => at,
    }
}

fn message(ink: Ink, text: &str, size: Size, rows: usize) -> Vec<Line> {
    wrap(text, size.inner(), rows)
        .iter()
        .map(|s| Line::new().plain("  ").add(ink, s))
        .collect()
}

impl Options {
    fn frame(&self, place: &'static str, footer: &'static str, body: Vec<Line>) -> Frame {
        let badge = match self.installed_version.as_deref() {
            Some(env!("CARGO_PKG_VERSION")) => "installed, signature verified",
            _ => "",
        };
        Frame {
            badge,
            place,
            body,
            footer,
            cursor: None,
        }
    }
}

impl Settings {
    fn fields(&self) -> [String; 3] {
        [
            self.min_tokens.to_string(),
            self.cache_hours.to_string(),
            self.workspace.clone(),
        ]
    }

    fn edited(&self, field: usize, value: &str) -> Result<Self, String> {
        let mut draft = self.clone();
        match field {
            0 => {
                draft.min_tokens = value
                    .parse()
                    .map_err(|_| "Enter a number from 100 to 1000000.")?
            }
            1 => draft.cache_hours = value.parse().map_err(|_| "Enter a number from 0 to 720.")?,
            _ => draft.workspace = value.to_owned(),
        }
        match field {
            0 if !(100..=1_000_000).contains(&draft.min_tokens) => {
                return Err("Enter a number from 100 to 1000000.".into());
            }
            1 if draft.cache_hours > 720 => return Err("Enter a number from 0 to 720.".into()),
            2 if !crate::valid_name(&draft.workspace) => {
                return Err("Use 1–96 characters. Start with a letter or number.".into());
            }
            _ => {}
        }
        Ok(draft)
    }
}

fn override_name(i: usize) -> Option<&'static str> {
    if env::var_os(VARS[i]).is_some() {
        Some(VARS[i])
    } else if i == 2 && env::var_os("FIELDKEEP_WORKSPACE").is_some() {
        Some("FIELDKEEP_WORKSPACE")
    } else {
        None
    }
}

impl Plan {
    fn short_error(&self, error: &str) -> String {
        let home = self.env.home.join("");
        error.replace(
            home.to_string_lossy().as_ref(),
            &format!("~{}", std::path::MAIN_SEPARATOR),
        )
    }

    fn problem_row(&self) -> usize {
        if self.runs.is_ok() {
            return 0;
        }
        if !(100..=1_000_000).contains(&self.settings.min_tokens) {
            return 1;
        }
        if self.settings.cache_hours > 720 {
            return 2;
        }
        match self.runs.as_ref().err() {
            Some(e) if e.contains(VARS[0]) => 1,
            Some(e) if e.contains(VARS[1]) => 2,
            _ => 3,
        }
    }

    fn review(&self, options: &Options, size: Size, at: usize) -> Frame {
        let action = match &self.saved {
            Some(s) if s != &self.settings => "Save changes",
            Some(_) => "Keep current settings",
            None if self.custom && self.settings != self.initial => "Save changes",
            None if self.custom => "Keep current settings",
            None => "Continue with these settings",
        };
        let selectable = self.runs.is_ok();
        let mut body = vec![
            Line::new().bold("  Review settings"),
            Line::new(),
            mark(at == 0).add(
                if !selectable {
                    Ink::Dim
                } else if at == 0 {
                    Ink::Accent
                } else {
                    Ink::Bold
                },
                action,
            ),
            Line::new(),
        ];
        let cols = size.inner().saturating_sub(16);
        for (i, text) in self.settings.fields().iter().enumerate() {
            let selected = at == i + 1;
            let label = mark(selected).add(
                if selected { Ink::Accent } else { Ink::Plain },
                pad(LABELS[i], 14),
            );
            let row = if self.problem_row() == i + 1 {
                let note = if i == 2 {
                    "  ! Unreachable"
                } else {
                    "  ! Check value"
                };
                label
                    .bold(clip(text, cols.saturating_sub(width(note))))
                    .add(Ink::Warn, note)
            } else if let Some(name) = override_name(i) {
                let note = format!("  ! overridden by {name}");
                label
                    .bold(clip(text, cols.saturating_sub(width(&note))))
                    .add(Ink::Warn, note)
            } else if i == 2 {
                let note = match &self.runs {
                    Ok(Some(n)) => format!("  · {n} saved runs"),
                    Ok(None) => "  · new".to_owned(),
                    Err(_) => String::new(),
                };
                label
                    .bold(clip(text, cols.saturating_sub(width(&note))))
                    .add(
                        if self.runs.is_err() {
                            Ink::Warn
                        } else {
                            Ink::Dim
                        },
                        note,
                    )
            } else {
                label.bold(text)
            };
            body.push(row);
        }
        let total = self.clients.len() + self.manual.len();
        let note = if self.env.var("CLAUDE_CONFIG_DIR").is_some() {
            "  ! CLAUDE_CONFIG_DIR set"
        } else {
            ""
        };
        body.push(
            Line::new()
                .plain("    Agents        ")
                .bold(format!("{total} detected"))
                .add(Ink::Warn, note),
        );
        body.push(Line::new());
        if let Err(error) = &self.runs {
            body.extend(message(
                Ink::Warn,
                &format!("! {}", self.short_error(error)),
                size,
                2,
            ));
            body.push(Line::new().dim("  Press Enter to retry or change the highlighted value."));
        } else {
            let hint = if at == 0 {
                "Press Enter to continue, or choose a setting to edit."
            } else {
                HINTS[at - 1]
            };
            body.push(Line::new().plain(format!("  {hint}")));
            if at > 0
                && let Some(name) = override_name(at - 1)
                && let Ok(active) = self.settings.apply_env()
            {
                body.push(Line::new().add(
                    Ink::Warn,
                    format!("  Active value from {name}: {}", active.fields()[at - 1]),
                ));
            } else if self.custom {
                body.push(Line::new().dim("  Existing agent-specific settings will be kept."));
            } else {
                body.push(Line::new().dim("  You can connect agents on the next screen."));
            }
        }
        options.frame(ONE, "↑↓ move   ↵ select   Esc quit   Ctrl+C quit", body)
    }

    fn editor(
        &self,
        options: &Options,
        size: Size,
        field: usize,
        input: &Editor,
        error: &str,
    ) -> Frame {
        let prompt = "    › ";
        let (value, col) = input.view(
            size.inner().saturating_sub(width(prompt)).max(1),
            password_in,
        );
        let mut body = vec![
            Line::new(),
            Line::new().bold(format!("  {}", LABELS[field])),
            Line::new(),
            Line::new().plain(format!("  {}", HINTS[field])),
            Line::new(),
            Line::new().accent(prompt).bold(value),
            Line::new(),
        ];
        body.extend(message(Ink::Bad, error, size, 2));
        body.resize(9, Line::new());
        if let Some(name) = override_name(field) {
            body.push(Line::new().add(Ink::Warn, format!("  ! overridden by {name}")));
        }
        if field == 2 {
            body.push(Line::new().dim("  Letters, numbers, dots, underscores and hyphens."));
        }
        let mut view = options.frame(
            ONE,
            "←→ edit   Ctrl+U clear   ↵ save   Esc back   Ctrl+C quit",
            body,
        );
        view.cursor = Some((5, width(prompt) + col));
        view
    }

    fn edit(&mut self, screen: &mut Screen, options: &Options, field: usize) -> io::Result<bool> {
        let mut input = Editor::new(&self.settings.fields()[field]);
        let mut error = String::new();
        loop {
            match screen.key(|size| self.editor(options, size, field, &input, &error))? {
                Key::Esc => return Ok(true),
                Key::Quit => return Ok(false),
                Key::Enter => match self.settings.edited(field, &input.value()) {
                    Ok(draft) => {
                        self.settings = draft;
                        self.refresh();
                        return Ok(true);
                    }
                    Err(e) => error = e,
                },
                key => {
                    if input.press(key) {
                        error.clear();
                    }
                }
            }
        }
    }

    fn applying(
        &self,
        options: &Options,
        size: Size,
        step: usize,
        failure: Option<(&str, usize)>,
    ) -> Frame {
        let title = if failure.is_some() {
            "  Setup could not finish"
        } else {
            "  Applying settings"
        };
        let mut body = vec![Line::new(), Line::new().bold(title), Line::new()];
        let active = self.settings.apply_env().unwrap_or_default();
        let detail = [
            format!(
                "{} tokens · {} h cache",
                active.min_tokens, active.cache_hours
            ),
            active.workspace,
            self.env.short(&self.config.path),
        ];
        for (i, label) in ["Check settings", "Open workspace", "Save preferences"]
            .into_iter()
            .enumerate()
        {
            let line = Line::new().plain("  ");
            let line = if i < step {
                line.add(Ink::Good, "✓")
            } else if i > step {
                line.dim("·")
            } else if failure.is_some() {
                line.add(Ink::Bad, "✗")
            } else {
                line.accent(SPINNER[i].to_string())
            };
            body.push(line.plain(format!("  {label:20}")).dim(&detail[i]));
        }
        if let Some((why, at)) = failure {
            body.push(Line::new());
            body.extend(message(Ink::Bad, &self.short_error(why), size, 3));
            body.resize(10, Line::new());
            body.push(mark(at == 0).bold("Retry"));
            body.push(mark(at == 1).bold("Back to settings"));
        }
        options.frame(
            ONE,
            if failure.is_some() {
                KEYS
            } else {
                "Ctrl+C quit"
            },
            body,
        )
    }

    fn finish(&self, options: &Options, size: Size, at: usize) -> Frame {
        let name = self.settings.apply_env().unwrap_or_default().workspace;
        let calls = self
            .runs
            .as_ref()
            .ok()
            .copied()
            .flatten()
            .unwrap_or_default();
        let mut body = vec![
            Line::new()
                .add(Ink::Good, "  ✓ ")
                .bold(format!("Workspace {} ready", clip(&name, 22)))
                .dim(format!(" · {calls} saved runs")),
            Line::new()
                .plain("    lyot discover")
                .dim("   Find costly past tool results"),
            Line::new()
                .plain("    lyot try FILE")
                .dim("   See what each field costs"),
            Line::new()
                .bold("  Connect agents")
                .dim("   Optional · for all your projects"),
        ];
        let count = self.clients.len();
        let checked = self
            .clients
            .iter()
            .filter(|c| c.link == Link::Selected)
            .count();
        let failed = self
            .clients
            .get(at)
            .into_iter()
            .chain(&self.clients)
            .find_map(|client| {
                if let Link::Failed(reason) = &client.link {
                    Some((client, reason))
                } else {
                    None
                }
            });
        // Two columns leave room for all eleven native integrations at the minimum width.
        let rows = count.div_ceil(2).max(1);
        let gap = size.inner() / 2;
        for row in 0..rows {
            let mut line = Line::new();
            for i in [row, row + rows] {
                let Some(client) = self.clients.get(i) else {
                    break;
                };
                let (box_text, ink) = match client.link {
                    Link::Connected => (" ✓  ", Ink::Good),
                    Link::Off => ("[ ] ", Ink::Plain),
                    Link::Selected => ("[x] ", Ink::Accent),
                    Link::Failed(_) => (" ✗  ", Ink::Bad),
                };
                let pos = if i == at { "  ▸ " } else { "    " };
                line = line.accent(pos).add(ink, box_text).add(
                    if i == at { Ink::Bold } else { ink },
                    pad(client.name(), gap.saturating_sub(8)),
                );
            }
            if count == 0 {
                line = Line::new().dim("    No supported agents found. Run lyot init later.")
            }
            body.push(line);
        }
        if !self.manual.is_empty() && body.len() < 10 {
            body.push(Line::new().dim(format!("  Skill only: {}", self.manual.join(", "))));
        }
        if self.clients.iter().any(|c| c.link == Link::Connected) && body.len() < 10 {
            body.push(
                Line::new()
                    .add(Ink::Good, "    ✓ connected")
                    .dim(" · start a new agent session"),
            );
        }
        body.resize(10, Line::new());
        if let Some((client, reason)) = failed {
            body.push(
                Line::new()
                    .add(
                        Ink::Warn,
                        format!("  By hand: lyot init --agent {}", client.agent.id),
                    )
                    .dim(format!("   {reason}")),
            );
        } else if !self.manual.is_empty() && rows == 6 {
            body.push(Line::new().dim(format!("  Skill only: {}", self.manual.join(", "))));
        } else {
            body.push(Line::new());
        }
        let action = match checked {
            0 => "Finish".into(),
            1 => "Connect 1 agent & finish".into(),
            n => format!("Connect {n} agents & finish"),
        };
        body.push(mark(at == count).accent(action));
        options.frame(
            TWO,
            "↑↓ move  Space toggle  ↵ confirm  Esc back  Ctrl+C quit",
            body,
        )
    }

    fn connect_screen(&mut self, options: &Options, screen: &mut Screen) -> io::Result<bool> {
        let end = self.clients.len();
        let mut at = 0;
        loop {
            match screen.key(|size| self.finish(options, size, at))? {
                Key::Quit => return Ok(false),
                Key::Esc => return Ok(true),
                Key::Char(' ') if at < end => {
                    let status = &mut self.clients[at].link;
                    if *status != Link::Connected {
                        *status = if *status == Link::Selected {
                            Link::Off
                        } else {
                            Link::Selected
                        };
                    }
                }
                Key::Enter => {
                    // A failed choice is only retried if checked again with Space.
                    if !self.clients.iter().any(|c| c.link == Link::Selected) {
                        return Ok(false);
                    }
                    match self.connect() {
                        Some(i) => at = i,
                        None => return Ok(false),
                    }
                }
                Key::Left | Key::Right if at < end => {
                    let column = end.div_ceil(2);
                    at = if at >= column {
                        at - column
                    } else {
                        (at + column).min(end)
                    };
                }
                key => at = moved(key, at, end + 1),
            }
        }
    }

    fn drive(&mut self, options: &Options, screen: &mut Screen) -> io::Result<()> {
        let mut at = self.problem_row();
        'review: loop {
            match screen.key(|size| self.review(options, size, at))? {
                Key::Quit | Key::Esc => return Ok(()),
                Key::Enter | Key::Right if at != 0 => {
                    if !self.edit(screen, options, at - 1)? {
                        return Ok(());
                    }
                    at = self.problem_row();
                }
                Key::Enter => {
                    self.refresh();
                    at = self.problem_row();
                    if at != 0 {
                        continue;
                    }
                    loop {
                        let mut current = 0;
                        let result = self.apply(|plan, n| {
                            current = n;
                            if screen.interrupted() {
                                return Err("Stopped.".into());
                            }
                            screen
                                .draw(|size| plan.applying(options, size, n, None))
                                .map_err(|e| e.to_string())
                        });
                        let Err(why) = result else { break };
                        let mut cursor = 0;
                        loop {
                            match screen.key(|size| {
                                self.applying(options, size, current, Some((&why, cursor)))
                            })? {
                                Key::Quit => return Ok(()),
                                Key::Esc => continue 'review,
                                Key::Enter if cursor == 0 => break,
                                Key::Enter => continue 'review,
                                key => cursor = moved(key, cursor, 2),
                            }
                        }
                    }
                    if !self.connect_screen(options, screen)? {
                        return Ok(());
                    }
                }
                key => at = moved(key, at, 4),
            }
        }
    }

    pub(super) fn summary(&self, options: &Options) -> Vec<String> {
        let mut lines = Vec::new();
        if self.applied {
            let active = self
                .saved
                .as_ref()
                .and_then(|s| s.apply_env().ok())
                .unwrap_or_default();
            lines.push(format!(
                "✓ Lyot is set up · workspace {}",
                clip(&active.workspace, 28)
            ));
            let connected = self.connected();
            lines.push(if connected.is_empty() {
                "  No agents connected · lyot init".into()
            } else {
                format!("  Connected: {}", clip(&connected.join(", "), 56))
            });
            lines.push("  lyot discover   Past costs    lyot try FILE   Field costs".into());
            lines.push("  lyot stats      Savings       lyot setup      Settings".into());
            let mut overrides: Vec<_> = (0..3).filter_map(override_name).collect();
            if self.env.var("CLAUDE_CONFIG_DIR").is_some() {
                overrides.push("CLAUDE_CONFIG_DIR");
            }
            if !overrides.is_empty() {
                lines.push(format!("  ! Active: {}", overrides.join(", ")))
            }
        } else {
            lines.push("Setup cancelled. Run lyot setup to resume.".into())
        }
        if let Some(hint) = &options.path_hint {
            let path = hint.to_string_lossy().replace(char::is_control, "");
            if cfg!(windows) {
                lines.push(format!(
                    "  $env:Path = '{};' + $env:Path",
                    path.replace('\'', "''")
                ));
            } else if let Ok(rel) = hint.strip_prefix(&self.env.home)
                && rel
                    .to_string_lossy()
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c))
            {
                lines.push(format!("  export PATH=\"$HOME/{}:$PATH\"", rel.display()));
            } else {
                lines.push(format!(
                    "  export PATH='{}':\"$PATH\"",
                    path.replace('\'', r#"'"'"'"#)
                ));
            }
        }
        lines
    }
}

pub(super) fn run(options: &Options, cli: &Cli) -> io::Result<String> {
    let mut screen = Screen::enter()?;
    let mut plan = std::thread::scope(|scope| -> io::Result<Plan> {
        let (tx, rx) = std::sync::mpsc::channel();
        scope.spawn(move || {
            let _ = tx.send(Plan::probe(options, cli));
        });
        for spinner in SPINNER.into_iter().cycle() {
            screen.draw(|size| {
                let text = format!("{spinner} Checking your workspace and agents…");
                let mut body = vec![Line::new(); 5];
                body.push(
                    Line::new()
                        .plain(" ".repeat(size.inner().saturating_sub(width(&text)) / 2))
                        .accent(text),
                );
                options.frame(ONE, "Ctrl+C quit", body)
            })?;
            use std::sync::mpsc::RecvTimeoutError;
            match rx.recv_timeout(std::time::Duration::from_millis(100)) {
                Ok(plan) => return plan.map_err(io::Error::other),
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        Err(io::Error::other("Could not check local settings."))
    })?;
    plan.drive(options, &mut screen)?;
    drop(screen);
    Ok(plan.summary(options).join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        harnesses::{self, env::Env, file::Config},
        setup::Client,
        tui::ROWS,
    };

    fn full(home: &std::path::Path) -> Plan {
        let env = Env::with(home.to_path_buf(), home.to_path_buf(), |_| None);
        let clients = harnesses::ALL
            .into_iter()
            .filter(|h| h.automatic())
            .map(|agent| Client {
                agent,
                link: Link::Off,
            })
            .collect();
        Plan {
            env,
            config: Config::read(&home.join("config.toml"), None).unwrap(),
            saved: None,
            initial: Settings::default(),
            settings: Settings::default(),
            clients,
            manual: vec!["Goose", "Aider", "Cline IDE", "Windsurf"],
            custom: false,
            runs: Ok(Some(1999)),
            applied: false,
        }
    }

    #[test]
    fn every_state_fits_in_the_same_frame() {
        let home = tempfile::tempdir().unwrap();
        let mut plan = full(home.path());
        assert_eq!(
            plan.short_error(&format!(
                "Unable to read {}.",
                home.path().join("file").display()
            )),
            format!("Unable to read ~{}file.", std::path::MAIN_SEPARATOR)
        );
        let options = Options {
            installed_version: Some(env!("CARGO_PKG_VERSION").into()),
            ..Options::default()
        };
        let long = "Long message ".repeat(25);
        for (cols, rows) in [
            (160, 19),
            (90, 28),
            (80, 24),
            (80, 18),
            (78, 16),
            (60, 16),
            (59, 16),
            (80, 15),
            (10, 3),
        ] {
            let size = Size { cols, rows };
            let check = |frame: Frame| {
                let shown = frame.rows(size);
                assert!(shown.iter().all(|line| line.width() <= cols.min(78)));
                if size.is_enough() {
                    assert_eq!(shown.len(), ROWS);
                } else {
                    assert!(shown.len() <= rows.min(4))
                }
                let output = frame.paint(size, true);
                assert!(!output.contains(['\n', '\r']) && !output.contains("hunter2"));
                shown.iter().map(Line::text).collect::<Vec<_>>().join("\n")
            };
            plan.runs = Ok(None);
            check(plan.review(&options, size, 0));
            for field in 0..3 {
                check(plan.editor(
                    &options,
                    size,
                    field,
                    &Editor::new("https://me:hunter2@example"),
                    &long,
                ));
            }
            for n in 0..3 {
                check(plan.applying(&options, size, n, None));
                check(plan.applying(&options, size, n, Some((&long, 1))));
            }
            plan.clients[0].link = Link::Off;
            let all = check(plan.finish(&options, size, 0));
            if size.is_enough() {
                assert_eq!(all.matches("[ ]").count(), 11);
                assert!(all.contains("Windsurf"));
            }
            plan.clients[0].link = Link::Selected;
            check(plan.finish(&options, size, 1));
            plan.clients[0].link = Link::Failed(long.clone());
            let failed = check(plan.finish(&options, size, 0));
            if size.is_enough() {
                assert!(failed.contains("By hand: lyot init --agent claude"));
            }
            plan.runs = Err(long.clone());
            assert_eq!(plan.problem_row(), 3);
            check(plan.review(&options, size, 3));
        }
    }

    #[test]
    fn summary_is_short_even_with_every_client_and_a_path_hint() {
        let home = tempfile::tempdir().unwrap();
        let mut plan = full(home.path());
        let options = Options {
            path_hint: Some(home.path().join(".local/bin")),
            ..Options::default()
        };
        plan.applied = true;
        plan.saved = Some(Settings::default());
        for client in &mut plan.clients {
            client.link = Link::Connected
        }
        let lines = plan.summary(&options).join("\n");
        assert!(lines.lines().count() <= 6);
        for cmd in ["lyot setup", "lyot try FILE", "lyot stats", "lyot discover"] {
            assert!(lines.contains(cmd))
        }
    }
}
