//! One frame on the alternate screen, drawn again from row 1 on every key and every resize.
//!
//! A frame has 16 rows: header, line, 12 rows of body, line, footer. Every row is cut to the window by
//! display width, and placed by its row number, so nothing can wrap or scroll.

use std::{
    collections::VecDeque,
    io::{self, Write as _},
    sync::{Mutex, Once, PoisonError},
};
use unicode_width::UnicodeWidthChar;

const BRAND_MARK: &str = "◔";
const BRAND_SLUG: &str = "lyot";
const BRAND_TITLE: &str = "Lyot";

pub const ROWS: usize = 16;
pub const BODY: usize = ROWS - 4;
const MIN_COLS: usize = 60;
const MAX_COLS: usize = 78;
pub const SPINNER: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];

// Text ------------------------------------------------------------------------

pub fn char_width(c: char) -> usize {
    c.width().unwrap_or(0)
}

pub fn width(text: &str) -> usize {
    text.chars().map(char_width).sum()
}

/// Cuts `text` to `cols` columns, with `…` in place of what is missing.
pub fn clip(text: &str, cols: usize) -> String {
    if width(text) <= cols {
        return text.to_string();
    }
    let mut used = 0;
    let mut kept: String = text
        .chars()
        .take_while(|c| {
            used += char_width(*c);
            used < cols
        })
        .collect();
    if cols > 0 {
        kept.push('…');
    }
    kept
}

pub fn pad(text: &str, cols: usize) -> String {
    let text = clip(text, cols);
    let gap = cols - width(&text);
    text + &" ".repeat(gap)
}

/// Breaks `text` at spaces into at most `rows` rows. Only a word wider than a row is broken itself.
pub fn wrap(text: &str, cols: usize, rows: usize) -> Vec<String> {
    let cols = cols.max(2);
    let mut done: Vec<String> = Vec::new();
    let mut row = String::new();
    for word in text.split_whitespace() {
        let mut word = word.to_string();
        if !row.is_empty() && width(&row) + 1 + width(&word) > cols {
            done.push(std::mem::take(&mut row));
        }
        while width(&word) > cols {
            let mut used = 0;
            let fits = word.chars().take_while(|c| {
                used += char_width(*c);
                used <= cols
            });
            let head: String = fits.collect();
            if head.is_empty() {
                break;
            }
            word = word[head.len()..].to_string();
            done.push(head);
        }
        if !row.is_empty() {
            row.push(' ');
        }
        row += &word;
    }
    if !row.is_empty() {
        done.push(row);
    }
    if done.len() > rows {
        let rest = done.split_off(rows.saturating_sub(1)).join(" ");
        done.push(clip(&rest, cols));
    }
    done
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ink {
    Plain,
    Bold,
    Dim,
    Accent,
    Good,
    Warn,
    Bad,
}

impl Ink {
    fn code(self) -> &'static str {
        match self {
            Self::Plain => "",
            Self::Bold => "1",
            Self::Dim => "2",
            Self::Accent => "1;38;5;75",
            Self::Good => "32",
            Self::Warn => "33",
            Self::Bad => "31",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Line(Vec<(Ink, String)>);

impl Line {
    pub fn new() -> Self {
        Self::default()
    }

    /// Names out of external configs or databases may hold control characters, which must never reach the terminal.
    pub fn add(mut self, ink: Ink, text: impl AsRef<str>) -> Self {
        self.0.push((
            ink,
            text.as_ref().chars().filter(|c| !c.is_control()).collect(),
        ));
        self
    }

    pub fn plain(self, text: impl AsRef<str>) -> Self {
        self.add(Ink::Plain, text)
    }
    pub fn bold(self, text: impl AsRef<str>) -> Self {
        self.add(Ink::Bold, text)
    }
    pub fn dim(self, text: impl AsRef<str>) -> Self {
        self.add(Ink::Dim, text)
    }
    pub fn accent(self, text: impl AsRef<str>) -> Self {
        self.add(Ink::Accent, text)
    }

    pub fn width(&self) -> usize {
        self.0.iter().map(|(_, text)| width(text)).sum()
    }

    #[cfg(test)]
    pub fn text(&self) -> String {
        self.0.iter().map(|(_, text)| text.as_str()).collect()
    }

    fn clip(self, cols: usize) -> Self {
        if self.width() <= cols {
            return self;
        }
        let mut left = cols;
        let mut kept = Vec::new();
        for (ink, text) in self.0 {
            if width(&text) >= left {
                kept.push((ink, clip(&(text + "  "), left)));
                break;
            }
            left -= width(&text);
            kept.push((ink, text));
        }
        Self(kept)
    }

    fn paint(&self, has_colour: bool) -> String {
        let paint = |(ink, text): &(Ink, String)| match ink.code() {
            code if has_colour && !code.is_empty() => format!("\x1b[{code}m{text}\x1b[0m"),
            _ => text.clone(),
        };
        self.0.iter().map(paint).collect()
    }
}

/// The start of a row that can be selected.
pub fn mark(is_selected: bool) -> Line {
    Line::new().accent(if is_selected { "  ▸ " } else { "    " })
}

// Frame -----------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct Frame {
    pub badge: &'static str,
    pub place: &'static str,
    pub body: Vec<Line>,
    pub footer: &'static str,
    /// Row in the body and column of the text cursor.
    pub cursor: Option<(usize, usize)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub cols: usize,
    pub rows: usize,
}

impl Size {
    pub fn is_enough(self) -> bool {
        self.cols >= MIN_COLS && self.rows >= ROWS
    }

    /// Columns between the margins.
    pub fn inner(self) -> usize {
        self.cols.min(MAX_COLS).saturating_sub(4)
    }
}

impl Frame {
    /// The rows of the whole window from the top. None is wider than the window.
    pub fn rows(&self, size: Size) -> Vec<Line> {
        if !size.is_enough() {
            let now = format!("This window is {}×{}.", size.cols, size.rows);
            let need = format!("{BRAND_TITLE} needs {MIN_COLS}×{ROWS}. Make it larger.");
            let brand = format!("{BRAND_MARK} {BRAND_SLUG}");
            let rows = [
                Line::new().accent(brand),
                Line::new().plain(now),
                Line::new().plain(need),
            ];
            let rows = rows.into_iter().chain([Line::new().dim("Ctrl+C quit")]);
            return rows
                .take(size.rows)
                .map(|row| row.clip(size.cols))
                .collect();
        }
        debug_assert!(
            self.body.len() <= BODY,
            "{} rows: {:?}",
            self.body.len(),
            self.body
        );
        let cols = size.cols.min(MAX_COLS);
        let edge = || Line::new().dim("─".repeat(cols));
        let head = Line::new()
            .accent(format!("  {BRAND_MARK} {BRAND_SLUG}"))
            .dim(concat!(" ", env!("CARGO_PKG_VERSION")));
        let badge = match self.badge {
            "" => head.clone(),
            badge => head.clone().add(Ink::Good, "   ✓ ").dim(badge),
        };
        let head = if badge.width() + width(self.place) + 4 <= cols {
            badge
        } else {
            head.add(Ink::Good, "   ✓ verified")
        };
        let gap = cols.saturating_sub(head.width() + width(self.place) + 2);
        let mut rows = vec![head.plain(" ".repeat(gap)).dim(self.place), edge()];
        rows.extend(self.body.iter().take(BODY).cloned());
        rows.resize(ROWS - 2, Line::new());
        rows.extend([edge(), Line::new().dim(format!("  {}", self.footer))]);
        rows.into_iter().map(|row| row.clip(cols)).collect()
    }

    /// Everything the terminal needs to show this frame, whatever it showed before.
    pub fn paint(&self, size: Size, has_colour: bool) -> String {
        let mut out = String::from("\x1b[?2026h\x1b[?25l\x1b[H\x1b[2J");
        for (n, row) in (1..).zip(self.rows(size)) {
            out += &format!("\x1b[{n};1H{}", row.paint(has_colour));
        }
        if let Some((row, col)) = self.cursor.filter(|_| size.is_enough()) {
            out += &format!("\x1b[{};{}H\x1b[?25h", row + 3, col.min(size.cols - 1) + 1);
        }
        out + "\x1b[?2026l"
    }
}

// Keys ------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Enter,
    Esc,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    Backspace,
    Delete,
    ClearLine,
    /// Ctrl+C, Ctrl+D, or a terminal that went away.
    Quit,
}

/// Turns bytes into keys. An Esc counts as a key of its own only once nothing follows it.
#[cfg(any(unix, test))]
#[derive(Default)]
struct Keys {
    waiting: Vec<u8>,
}

#[cfg(any(unix, test))]
impl Keys {
    fn feed(&mut self, bytes: &[u8]) -> Vec<Key> {
        self.waiting.extend(bytes);
        let mut keys = Vec::new();
        while let Some((used, key)) = Self::first(&self.waiting) {
            self.waiting.drain(..used);
            keys.extend(key);
        }
        keys
    }

    #[cfg(unix)]
    /// Nothing came for a while.
    fn rest(&mut self) -> Option<Key> {
        let is_esc = self.waiting.first() == Some(&0x1b);
        self.waiting.clear();
        is_esc.then_some(Key::Esc)
    }

    /// The first key and its length, or `None` while bytes are missing.
    fn first(bytes: &[u8]) -> Option<(usize, Option<Key>)> {
        let first = *bytes.first()?;
        let one = |key| Some((1, Some(key)));
        match first {
            3 | 4 => one(Key::Quit),
            b'\r' | b'\n' => one(Key::Enter),
            127 | 8 => one(Key::Backspace),
            21 => one(Key::ClearLine),
            1 => one(Key::Home),
            5 => one(Key::End),
            0x1b => match *bytes.get(1)? {
                b'[' | b'O' => {
                    let end = 2 + bytes[2..].iter().position(|b| (0x40..=0x7e).contains(b))?;
                    let key = match (&bytes[2..end], bytes[end]) {
                        (_, b'A') => Some(Key::Up),
                        (_, b'B') => Some(Key::Down),
                        (_, b'C') => Some(Key::Right),
                        (_, b'D') => Some(Key::Left),
                        (_, b'H') | (b"1" | b"7", b'~') => Some(Key::Home),
                        (_, b'F') | (b"4" | b"8", b'~') => Some(Key::End),
                        (b"3", b'~') => Some(Key::Delete),
                        _ => None,
                    };
                    Some((end + 1, key))
                }
                0x1b => one(Key::Esc),
                // Alt with a letter.
                _ => Some((2, None)),
            },
            0..0x20 => Some((1, None)),
            _ => {
                let long = match first {
                    0..0x80 => 1,
                    0xc0..0xe0 => 2,
                    0xe0..0xf0 => 3,
                    0xf0..0xf8 => 4,
                    _ => return Some((1, None)),
                };
                let raw = bytes.get(..long)?;
                match std::str::from_utf8(raw).ok().and_then(|s| s.chars().next()) {
                    Some(c) if !c.is_control() => Some((long, Some(Key::Char(c)))),
                    Some(_) => Some((long, None)),
                    None => Some((1, None)),
                }
            }
        }
    }
}

// Text input ------------------------------------------------------------------

/// One line of text with a cursor that counts characters.
#[derive(Debug, Clone, Default)]
pub struct Editor {
    text: Vec<char>,
    at: usize,
}

impl Editor {
    pub fn new(text: &str) -> Self {
        let text: Vec<char> = text.chars().filter(|c| !c.is_control()).collect();
        Self {
            at: text.len(),
            text,
        }
    }

    pub fn value(&self) -> String {
        self.text.iter().collect()
    }

    /// Returns whether the key belongs to the editor.
    pub fn press(&mut self, key: Key) -> bool {
        match key {
            Key::Char(c) => {
                self.text.insert(self.at, c);
                self.at += 1;
            }
            Key::Left => self.at = self.at.saturating_sub(1),
            Key::Right => self.at = (self.at + 1).min(self.text.len()),
            Key::Home => self.at = 0,
            Key::End => self.at = self.text.len(),
            Key::Backspace if self.at > 0 => {
                self.at -= 1;
                self.text.remove(self.at);
            }
            Key::Delete if self.at < self.text.len() => {
                self.text.remove(self.at);
            }
            Key::Backspace | Key::Delete => {}
            Key::ClearLine => *self = Self::default(),
            _ => return false,
        }
        true
    }

    /// What to show in `cols` columns, and the column of the cursor in it. Long text scrolls sideways.
    pub fn view(
        &self,
        cols: usize,
        is_secret: impl Fn(&[char]) -> std::ops::Range<usize>,
    ) -> (String, usize) {
        let secret = is_secret(&self.text);
        let shown: Vec<char> = self
            .text
            .iter()
            .enumerate()
            .map(|(n, c)| if secret.contains(&n) { '•' } else { *c })
            .collect();
        let wide = |chars: &[char]| chars.iter().map(|c| char_width(*c)).sum::<usize>();
        // The cursor needs a column behind the last character.
        let mut from = 0;
        while wide(&shown[from..self.at]) >= cols && from < self.at {
            from += 1;
        }
        let mut used = 0;
        let visible = shown[from..].iter().take_while(|c| {
            used += char_width(**c);
            used <= cols
        });
        (visible.collect(), wide(&shown[from..self.at]))
    }
}

/// Masks a password inside a URL while it is being typed (both `user:pass@` and `?password=`).
pub fn password_in(url: &[char]) -> std::ops::Range<usize> {
    let find = |from: usize, what: &str| {
        let what: Vec<char> = what.chars().collect();
        url[from..]
            .windows(what.len())
            .position(|w| w.iter().zip(&what).all(|(a, b)| a.eq_ignore_ascii_case(b)))
    };
    let start = find(0, "://").map_or(0, |at| at + 3);
    let query = url[start..]
        .iter()
        .position(|c| *c == '?')
        .map_or(url.len(), |at| start + at);
    let host = url[start..]
        .iter()
        .rposition(|c| *c == '@')
        .map(|at| start + at);
    if let Some(colon) = url[start..]
        .iter()
        .position(|c| *c == ':')
        .map(|at| start + at + 1)
    {
        match host {
            Some(host) if colon <= host => return colon..host,
            Some(_) => {}
            // `host:5432/name` is a port, not a password; `user:secret` may become a password.
            None => {
                let digits = url[colon..]
                    .iter()
                    .take_while(|c| c.is_ascii_digit())
                    .count();
                let is_port = url.get(colon + digits).is_some_and(|c| *c == '/');
                if !is_port {
                    return colon..url.len();
                }
            }
        }
    }
    match find(query, "password=") {
        Some(at) => {
            let from = query + at + "password=".len();
            let long = url[from..]
                .iter()
                .position(|c| *c == '&')
                .unwrap_or(url.len() - from);
            from..from + long
        }
        None => 0..0,
    }
}

// Screen ----------------------------------------------------------------------

static BEFORE: Mutex<Option<sys::Before>> = Mutex::new(None);
static HOOK: Once = Once::new();

fn write(text: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(text.as_bytes())?;
    out.flush()
}

fn restore() {
    let Some(before) = BEFORE.lock().unwrap_or_else(PoisonError::into_inner).take() else {
        return;
    };
    let _ = write("\x1b[?2026l\x1b[0m\x1b[?7h\x1b[?25h\x1b[?1049l");
    sys::restore(&before);
}

pub struct Screen {
    input: sys::Input,
    pending: VecDeque<Key>,
}

impl Drop for Screen {
    fn drop(&mut self) {
        restore();
    }
}

impl Screen {
    pub fn enter() -> io::Result<Self> {
        HOOK.call_once(|| {
            let previous = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                restore();
                previous(info);
            }));
        });
        let input = sys::Input::new()?;
        let screen = Self {
            input,
            pending: VecDeque::new(),
        };
        *BEFORE.lock().unwrap_or_else(PoisonError::into_inner) = Some(sys::raw()?);
        write("\x1b[?1049h\x1b[?7l\x1b[?25l")?;
        Ok(screen)
    }

    pub fn draw(&self, view: impl FnOnce(Size) -> Frame) -> io::Result<()> {
        let size = sys::size();
        write(&view(size).paint(size, true))
    }

    pub fn interrupted(&self) -> bool {
        self.input.interrupted()
    }

    /// Redraw even when idle on resize. Ignore actions hidden by the small-window notice.
    pub fn key(&mut self, view: impl Fn(Size) -> Frame) -> io::Result<Key> {
        let mut last = None;
        loop {
            if self.interrupted() {
                return Ok(Key::Quit);
            }
            let size = sys::size();
            if last != Some(size) {
                write(&view(size).paint(size, true))?;
                last = Some(size);
            }
            if let Some(key) = self.pending.pop_front() {
                if size.is_enough() || key == Key::Quit {
                    return Ok(key);
                }
            } else {
                self.input.read(&mut self.pending)?;
            }
        }
    }
}

#[cfg(unix)]
mod sys {
    use super::{Key, Keys, Size, VecDeque, io};
    use rustix::termios::{
        InputModes, LocalModes, OptionalActions, SpecialCodeIndex, Termios, tcgetattr,
        tcgetwinsize, tcsetattr,
    };
    use signal_hook::{
        consts::{SIGHUP, SIGINT, SIGTERM},
        flag,
    };
    use std::{
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::{Duration, Instant},
    };

    pub type Before = Termios;

    pub fn raw() -> io::Result<Before> {
        let before = tcgetattr(io::stdin())?;
        let mut raw = before.clone();
        raw.local_modes
            .remove(LocalModes::ICANON | LocalModes::ECHO | LocalModes::ISIG | LocalModes::IEXTEN);
        raw.input_modes.remove(InputModes::IXON);
        // VTIME bounds the wait for a lone Escape, a resize or a pending signal on macOS and Linux.
        raw.special_codes[SpecialCodeIndex::VMIN] = 0;
        raw.special_codes[SpecialCodeIndex::VTIME] = 1;
        tcsetattr(io::stdin(), OptionalActions::Now, &raw)?;
        Ok(before)
    }

    pub fn restore(before: &Before) {
        let _ = tcsetattr(io::stdin(), OptionalActions::Flush, before);
    }

    pub fn size() -> Size {
        match tcgetwinsize(io::stdout()) {
            Ok(s) if s.ws_col > 0 && s.ws_row > 0 => Size {
                cols: s.ws_col.into(),
                rows: s.ws_row.into(),
            },
            _ => Size { cols: 80, rows: 24 },
        }
    }

    #[derive(Default)]
    pub struct Input {
        keys: Keys,
        quit: Arc<AtomicBool>,
        signals: Vec<signal_hook::SigId>,
    }

    impl Drop for Input {
        fn drop(&mut self) {
            for signal in self.signals.drain(..) {
                signal_hook::low_level::unregister(signal);
            }
        }
    }

    impl Input {
        pub fn new() -> io::Result<Self> {
            let mut input = Self::default();
            for signal in [SIGTERM, SIGHUP, SIGINT] {
                input
                    .signals
                    .push(flag::register(signal, Arc::clone(&input.quit))?);
            }
            Ok(input)
        }

        pub fn interrupted(&self) -> bool {
            self.quit.load(Ordering::Relaxed)
        }

        pub fn read(&mut self, pending: &mut VecDeque<Key>) -> io::Result<()> {
            let mut bytes = [0; 256];
            let began = Instant::now();
            match rustix::io::read(io::stdin(), &mut bytes) {
                Ok(0) if began.elapsed() < Duration::from_millis(20) => {
                    pending.push_back(Key::Quit)
                }
                Ok(0) => pending.extend(self.keys.rest()),
                Ok(n) => pending.extend(self.keys.feed(&bytes[..n])),
                Err(rustix::io::Errno::INTR | rustix::io::Errno::AGAIN) => (),
                Err(e) => return Err(e.into()),
            }
            Ok(())
        }
    }
}

#[cfg(windows)]
mod sys {
    use super::{Key, Size, VecDeque, io};
    use crossterm::{
        event::{self, Event, KeyCode as Code, KeyEventKind, KeyModifiers},
        terminal,
    };
    use std::time::Duration;

    pub struct Before;
    pub struct Input;
    pub fn raw() -> io::Result<Before> {
        if !crossterm::ansi_support::supports_ansi() {
            return Err(io::Error::other(
                "Use Windows Terminal or lyot setup --non-interactive.",
            ));
        }
        terminal::enable_raw_mode()?;
        Ok(Before)
    }
    pub fn restore(_: &Before) {
        let _ = terminal::disable_raw_mode();
    }
    pub fn size() -> Size {
        let (cols, rows) = terminal::size().unwrap_or((80, 24));
        Size {
            cols: cols.into(),
            rows: rows.into(),
        }
    }
    impl Input {
        pub fn new() -> io::Result<Self> {
            Ok(Self)
        }
        pub fn interrupted(&self) -> bool {
            false
        }
        pub fn read(&mut self, pending: &mut VecDeque<Key>) -> io::Result<()> {
            if !event::poll(Duration::from_millis(100))? {
                return Ok(());
            }
            let Event::Key(k) = event::read()? else {
                return Ok(());
            };
            if k.kind == KeyEventKind::Release {
                return Ok(());
            }
            let key = match (k.code, k.modifiers.contains(KeyModifiers::CONTROL)) {
                (Code::Char('c' | 'd'), true) => Key::Quit,
                (Code::Char('u'), true) => Key::ClearLine,
                (Code::Char('a'), true) | (Code::Home, _) => Key::Home,
                (Code::Char('e'), true) | (Code::End, _) => Key::End,
                (Code::Char(c), false) if !c.is_control() => Key::Char(c),
                (Code::Up, _) => Key::Up,
                (Code::Down, _) => Key::Down,
                (Code::Left, _) => Key::Left,
                (Code::Right, _) => Key::Right,
                (Code::Enter, _) => Key::Enter,
                (Code::Esc, _) => Key::Esc,
                (Code::Backspace, _) => Key::Backspace,
                (Code::Delete, _) => Key::Delete,
                _ => return Ok(()),
            };
            pending.push_back(key);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(editor: &mut Editor, keys: &[Key]) {
        for key in keys {
            assert!(editor.press(*key));
        }
    }

    fn nothing(_: &[char]) -> std::ops::Range<usize> {
        0..0
    }

    #[test]
    fn the_editor_counts_wide_characters_as_two_columns() {
        let mut editor = Editor::new("a李b");
        assert_eq!(editor.view(20, nothing), ("a李b".into(), 4));
        typed(&mut editor, &[Key::Left]);
        assert_eq!(editor.view(20, nothing).1, 3);
        typed(&mut editor, &[Key::Backspace]);
        assert_eq!(editor.view(20, nothing), ("ab".into(), 1));
        typed(
            &mut editor,
            &[
                Key::Char('é'),
                Key::Char('李'),
                Key::Home,
                Key::Delete,
                Key::End,
                Key::Char('Z'),
            ],
        );
        assert_eq!(
            (editor.value().as_str(), editor.view(20, nothing).1),
            ("é李bZ", 5)
        );
        typed(&mut editor, &[Key::ClearLine]);
        assert_eq!(
            (editor.value().as_str(), editor.view(20, nothing)),
            ("", (String::new(), 0))
        );
    }

    #[test]
    fn a_password_is_never_shown_while_it_is_typed() {
        let url = "postgres://me:hunter2@db:5432/x";
        let mut editor = Editor::default();
        for c in url.chars() {
            editor.press(Key::Char(c));
            let (shown, _) = editor.view(80, password_in);
            assert!(!shown.contains(":h"), "{shown}");
        }
        assert_eq!(
            editor.view(80, password_in).0,
            "postgres://me:•••••••@db:5432/x"
        );
    }

    #[test]
    fn keys_survive_any_split() {
        let raw = b"\x1b[A\x1b[1;5B\x1bOC\x1b[3~\x1b[H\xe6\x9d\x8e\r\x03\x15";
        let wanted = [
            Key::Up,
            Key::Down,
            Key::Right,
            Key::Delete,
            Key::Home,
            Key::Char('李'),
            Key::Enter,
            Key::Quit,
            Key::ClearLine,
        ];
        let mut keys = Keys::default();
        let found: Vec<Key> = raw.iter().flat_map(|b| keys.feed(&[*b])).collect();
        assert_eq!(found, wanted);
    }

    #[test]
    fn a_frame_has_the_same_rows_at_any_size() {
        let frame = Frame {
            badge: "installed, signature verified",
            place: "Set up · 1 of 2",
            body: vec![Line::new().plain("李".repeat(200)); BODY],
            footer: "↑↓ move",
            cursor: Some((3, 500)),
        };
        for (cols, rows) in [(160, 19), (90, 28), (80, 24), (80, 18), (78, 16), (60, 16)] {
            let shown = frame.rows(Size { cols, rows });
            assert_eq!(shown.len(), ROWS);
            assert!(shown.iter().all(|row| row.width() <= cols.min(MAX_COLS)));
        }
        assert!(
            !frame
                .paint(Size { cols: 80, rows: 18 }, true)
                .contains('\n')
        );
    }
}
