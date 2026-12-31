//! Static PNG export shared by lyot stats --save and lyot hello --save.
use std::io::{self, Write};
use std::path::{Path, PathBuf};
pub(crate) type Rgb = [u8; 3];

pub(crate) const COLS: usize = 76;
pub(crate) const ROWS: usize = 21;
// why: the font of the picture holds ASCII and these, in this order
const LETTERS: &str = "·→←×✓─│●…▸↵–▲▼";

#[derive(Clone, Copy, PartialEq)]
enum Cell {
    Glyph(char, Rgb, Rgb, bool),
    Halves(Rgb, Rgb),
}

#[derive(Clone)]
pub(crate) struct Sheet {
    cells: Vec<Cell>,
}

#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub(crate) fn mix(a: Rgb, b: Rgb, share: f32) -> Rgb {
    let s = share.clamp(0.0, 1.0);
    std::array::from_fn(|i| {
        (f32::from(a[i]) + (f32::from(b[i]) - f32::from(a[i])) * s).round() as u8
    })
}

impl Sheet {
    #[cfg(test)]
    pub(crate) fn labels(&self) -> String {
        self.cells
            .iter()
            .map(|cell| match cell {
                Cell::Glyph(ch, ..) => *ch,
                _ => ' ',
            })
            .collect()
    }

    pub fn new(paper: Rgb) -> Self {
        Self {
            cells: vec![Cell::Halves(paper, paper); COLS * ROWS],
        }
    }

    fn at(x: i32, row: i32) -> Option<usize> {
        let (x, row) = (usize::try_from(x).ok()?, usize::try_from(row).ok()?);
        (x < COLS && row < ROWS).then_some(row * COLS + x)
    }

    pub fn text(&mut self, x: i32, row: i32, text: &str, ink: Rgb) {
        self.write(x, row, text, ink, false);
    }

    pub fn bold(&mut self, x: i32, row: i32, text: &str, ink: Rgb) {
        self.write(x, row, text, ink, true);
    }

    pub fn right(&mut self, end: i32, row: i32, text: &str, ink: Rgb) {
        let long = i32::try_from(text.chars().count()).unwrap_or(0);
        self.write(end - long, row, text, ink, false);
    }

    fn write(&mut self, x: i32, row: i32, text: &str, ink: Rgb, is_bold: bool) {
        for (x, ch) in (x..).zip(text.chars()) {
            let Some(i) = Self::at(x, row) else { continue };
            let paper = match self.cells[i] {
                Cell::Glyph(_, _, paper, _) => paper,
                Cell::Halves(_, below) => below,
            };
            self.cells[i] = Cell::Glyph(printable(ch), ink, paper, is_bold);
        }
    }

    pub fn dot(&mut self, x: i32, y: i32, ink: Rgb, share: f32) {
        let Some(i) = Self::at(x, y.div_euclid(2)) else {
            return;
        };
        let (mut above, mut below) = match self.cells[i] {
            Cell::Halves(above, below) => (above, below),
            Cell::Glyph(_, _, paper, _) => (paper, paper),
        };
        if y.rem_euclid(2) == 0 {
            above = mix(above, ink, share);
        } else {
            below = mix(below, ink, share);
        }
        self.cells[i] = Cell::Halves(above, below);
    }

    pub fn block(&mut self, x: i32, y: i32, wide: i32, high: i32, ink: Rgb) {
        for y in y..y + high {
            for x in x..x + wide {
                self.dot(x, y, ink, 1.0);
            }
        }
    }

    // why: figures of seven dots stay readable in a small screenshot, where the text around them does not
    pub fn big(&mut self, x: i32, y: i32, text: &str, ink: Rgb) -> i32 {
        let mut at = x;
        for ch in text.chars() {
            let (wide, rows): (i32, [u8; 7]) = match ch {
                '0' => (5, [14, 17, 17, 17, 17, 17, 14]),
                '1' => (3, [2, 6, 2, 2, 2, 2, 7]),
                '2' => (5, [14, 17, 1, 6, 8, 16, 31]),
                '3' => (5, [30, 1, 1, 14, 1, 1, 30]),
                '4' => (5, [18, 18, 18, 31, 2, 2, 2]),
                '5' => (5, [31, 16, 30, 1, 1, 17, 14]),
                '6' => (5, [14, 16, 30, 17, 17, 17, 14]),
                '7' => (5, [31, 1, 2, 4, 4, 8, 8]),
                '8' => (5, [14, 17, 17, 14, 17, 17, 14]),
                '9' => (5, [14, 17, 17, 17, 15, 1, 14]),
                ',' => (2, [0, 0, 0, 0, 0, 1, 2]),
                '.' => (1, [0, 0, 0, 0, 0, 0, 1]),
                '×' => (5, [0, 17, 10, 4, 10, 17, 0]),
                _ => (2, [0; 7]),
            };
            for (y, row) in (y..).zip(rows) {
                for bit in 0..wide {
                    if row >> (wide - 1 - bit) & 1 == 1 {
                        self.dot(at + bit, y, ink, 1.0);
                    }
                }
            }
            at += wide + 1;
        }
        at
    }

    // why: one line and a high-contrast framed mark, bottom right, so the card stays about the product
    pub fn agentoss(&mut self, _ink: Rgb, quiet: Rgb, _paper: Rgb) {
        const BORDER: Rgb = [244, 246, 248];
        const FILL: Rgb = [14, 18, 22];
        const WIRE: Rgb = [176, 186, 196];
        const PIN: Rgb = [53, 199, 178];
        let (x, y) = (66, 31);
        self.block(x, y, 9, 9, BORDER);
        self.block(x + 1, y + 1, 7, 7, FILL);
        self.block(x + 2, y + 2, 1, 1, BORDER);
        self.block(x + 4, y + 2, 3, 1, WIRE);
        self.block(x + 2, y + 4, 3, 3, PIN);
        self.block(x + 6, y + 4, 1, 3, BORDER);
        self.right(65, 19, "Powered by AgentOSS", quiet);
    }

    pub fn png(&self, font: &[u8]) -> io::Result<Vec<u8>> {
        const A_GLYPH: usize = 225;
        let font = miniz_oxide::inflate::decompress_to_vec_zlib(font)
            .map_err(|_| io::Error::other("the font of the card is broken"))?;
        let per_weight = 95 + LETTERS.chars().count();
        let place = |ch: char| match u32::from(ch) {
            code @ 32..=126 => usize::try_from(code - 32).unwrap_or(0),
            _ => LETTERS.chars().position(|l| l == ch).map_or(31, |i| 95 + i),
        };
        let paper = match self.cells[0] {
            Cell::Halves(paper, _) | Cell::Glyph(_, _, paper, _) => paper,
        };
        let mut raw = Vec::with_capacity(630 * 3_601);
        for y in 0..630 {
            raw.push(0);
            raw.extend(paper.repeat(30));
            for cell in &self.cells[y / 30 * COLS..(y / 30 + 1) * COLS] {
                match *cell {
                    Cell::Halves(above, below) => {
                        raw.extend(if y % 30 < 15 { above } else { below }.repeat(15));
                    }
                    Cell::Glyph(ch, ink, paper, is_bold) => {
                        let glyph = place(ch) + if is_bold { per_weight } else { 0 };
                        for x in 0..15 {
                            let dot = y % 30 * 15 + x;
                            let pair = font.get(glyph * A_GLYPH + dot / 2).copied().unwrap_or(0);
                            let share = if dot % 2 == 0 { pair >> 4 } else { pair & 15 };
                            raw.extend(mix(paper, ink, f32::from(share) / 15.0));
                        }
                    }
                }
            }
            raw.extend(paper.repeat(30));
        }
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut part = |name: &[u8; 4], data: &[u8]| {
            let long = u32::try_from(data.len()).unwrap_or(0);
            png.extend(long.to_be_bytes());
            let begin = png.len();
            png.extend(name);
            png.extend(data);
            let sum = checksum(&png[begin..]);
            png.extend(sum.to_be_bytes());
        };
        part(b"IHDR", &[0, 0, 4, 176, 0, 0, 2, 118, 8, 2, 0, 0, 0]);
        part(
            b"IDAT",
            &miniz_oxide::deflate::compress_to_vec_zlib(&raw, 6),
        );
        part(b"IEND", &[]);
        Ok(png)
    }
}

// why: a name found on a computer can hold control codes or wide letters, and both would tear the card apart
fn printable(ch: char) -> char {
    match ch {
        ' '..='~' | '\u{a1}'..='\u{ac}' | '\u{ae}'..='\u{24f}' => ch,
        _ if LETTERS.contains(ch) => ch,
        _ => '?',
    }
}

fn checksum(data: &[u8]) -> u32 {
    !data.iter().fold(u32::MAX, |sum, byte| {
        (0..8).fold(sum ^ u32::from(*byte), |sum, _| {
            sum >> 1 ^ (0xEDB8_8320 * (sum & 1))
        })
    })
}

impl Sheet {
    pub fn save_as(&self, path: Option<&Path>, stem: &str, force: bool) -> Result<PathBuf, String> {
        let failed = "Unable to save the card. Check the folder and its permissions.";
        let png = self
            .png(include_bytes!("../assets/card-font.bin"))
            .map_err(|_| failed)?;
        let Some(path) = path else {
            return numbered(Path::new(""), stem, &png).map_err(|_| failed.into());
        };
        match create_png(path, &png) {
            Ok(()) => return Ok(path.to_owned()),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err(failed.into()),
        }
        if !force {
            return Err(
                "That file already exists. Choose another path or pass --force for a regular file."
                    .into(),
            );
        }
        // Never open the existing name for writing. A swapped link cannot
        // redirect PNG bytes to its target, nor can an existing hard link.
        if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
            return Err(
                "Refusing to overwrite a symlink or special file. Choose another path.".into(),
            );
        }
        let tmp = path.with_file_name(format!(
            ".lyot-{:016x}.tmp",
            rand::RngCore::next_u64(&mut rand::rngs::OsRng)
        ));
        create_png(&tmp, &png).map_err(|_| failed)?;
        if std::fs::rename(&tmp, path).is_err() {
            let _ = std::fs::remove_file(tmp);
            return Err(failed.into());
        }
        Ok(path.to_owned())
    }
}

/// A link that the system did not set up. On a Mac, /tmp and /var are links too, and only root can make those.
fn foreign_link(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| {
        #[cfg(unix)]
        let system = std::os::unix::fs::MetadataExt::uid(&m) == 0;
        #[cfg(not(unix))]
        let system = false;
        m.is_symlink() && !system
    })
}

fn create_png(path: &Path, png: &[u8]) -> io::Result<()> {
    if path.ancestors().skip(1).any(foreign_link) {
        return Err(io::Error::other("choose a folder without symbolic links"));
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    if let Err(error) = file.write_all(png) {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(error);
    }
    Ok(())
}

fn numbered(folder: &Path, stem: &str, png: &[u8]) -> io::Result<PathBuf> {
    for n in 1..=u32::MAX {
        let name = if n == 1 {
            format!("{stem}.png")
        } else {
            format!("{stem}-{n}.png")
        };
        let path = folder.join(name);
        match create_png(&path, png) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("there are too many cards already"))
}

pub(crate) fn in_home(path: &Path) -> String {
    match std::env::home_dir().and_then(|home| path.strip_prefix(home).ok().map(Path::to_path_buf))
    {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_checksums_are_right() {
        assert_eq!(checksum(b"IEND"), 0xAE42_6082);
    }

    #[cfg(unix)]
    #[test]
    fn only_the_links_of_the_system_may_lead_to_a_card() {
        for path in ["/tmp", "/var", "/var/run", "/bin"] {
            assert!(!foreign_link(Path::new(path)), "{path}");
        }
        let dir = tempfile::tempdir().unwrap();
        let (folder, link) = (dir.path().join("folder"), dir.path().join("link"));
        std::fs::create_dir(&folder).unwrap();
        std::os::unix::fs::symlink(&folder, &link).unwrap();
        create_png(&folder.join("card.png"), b"png").unwrap();
        if std::os::unix::fs::MetadataExt::uid(&link.symlink_metadata().unwrap()) != 0 {
            assert!(create_png(&link.join("other.png"), b"png").is_err());
            assert!(!folder.join("other.png").exists());
        }
    }

    #[test]
    fn colours_interpolate_and_clamp() {
        assert_eq!(mix([0; 3], [200; 3], 0.5), [100; 3]);
        assert_eq!(mix([0; 3], [200; 3], 2.0), [200; 3]);
    }

    #[test]
    fn labels_stay_inside_the_image() {
        let mut sheet = Sheet::new([0; 3]);
        sheet.text(75, 0, "xyz", [9; 3]);
        sheet.dot(-1, -1, [9; 3], 1.0);
        assert!(sheet.labels().contains('x') && !sheet.labels().contains('y'));
    }
}
