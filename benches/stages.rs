//! Time each stage of a filter on its own, on short and on long made-up input.
//!
//! ```sh
//! cargo bench --bench stages                      # print a table
//! cargo bench --bench stages -- --save before     # and keep it as "before"
//! cargo bench --bench stages -- --against before  # compare with "before"
//! cargo bench --bench stages -- count 1MB         # only stages with these words
//! ```
//!
//! A slower stage shows which part of a change cost time: reading JSON,
//! counting tokens, choosing fields or writing a view. Short and long inputs
//! are apart, because work that does not grow with the input hides in a long
//! one. The table gives the least time of several samples, which a busy
//! machine disturbs least, and the spread up to the median.
//!
//! `cargo bench` uses the release profile. The program that ships for Linux is
//! built with other settings, so use those to see what a user gets:
//!
//! ```sh
//! CARGO_PROFILE_BENCH_OPT_LEVEL=z CARGO_PROFILE_BENCH_LTO=fat \
//! CARGO_PROFILE_BENCH_CODEGEN_UNITS=1 cargo bench --bench stages
//! ```
//!
//! This uses no benchmark library, so that the program's lock file and its
//! notices stay as they are. For whole runs of the program, with start-up and
//! peak memory, see `benches/cli.py`.
use lyot::engine::{self, Profile};
use std::{
    env, fs,
    hint::black_box,
    path::PathBuf,
    process::ExitCode,
    time::{Duration, Instant},
};

const WORDS: [&str; 24] = [
    "build",
    "passed",
    "failed",
    "linux",
    "cache",
    "retry",
    "timeout",
    "review",
    "release",
    "token",
    "filter",
    "record",
    "naïve",
    "Zürich",
    "東京",
    "данные",
    "😀",
    "tab\there",
    "quote\"mark",
    "line\nbreak",
    "https://example.test/a/b?c=1&d=2",
    "1e-7",
    "0x1f",
    "null",
];

/// The same numbers on every run and every machine.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % limit
    }

    /// Some words as a JSON string: at least `least`, and fewer than `more` on top.
    fn words(&mut self, least: u64, more: u64) -> String {
        let mut text = String::new();
        for _ in 0..least + self.below(more) {
            let word = usize::try_from(self.below(WORDS.len() as u64)).unwrap_or(0);
            text.push_str(WORDS.get(word).copied().unwrap_or("word"));
            text.push(' ');
        }
        serde_json::Value::from(text).to_string()
    }
}

/// A list of records like those of an issue tracker, about this many bytes.
fn records(size: usize) -> String {
    let mut random = Random(size as u64);
    let words = if size < 8192 { 3 } else { 90 };
    let mut out = String::from("[");
    for number in 1u64.. {
        let record = format!(
            r#"{{"id":{},"number":{number},"title":{},"state":"{}","locked":{},"user":{{"login":"user{}","id":{}}},"labels":[{{"name":"bug","color":"d73a4a"}}],"assignee":null,"comments":{},"score":{}.5,"created_at":"2026-01-{:02}T00:00:00Z","body":{}}}"#,
            9_007_199_254_740_993 + number * 7919,
            random.words(4, 6),
            ["open", "closed", "merged"]
                .get(usize::try_from(random.below(3)).unwrap_or(0))
                .copied()
                .unwrap_or("open"),
            random.below(9) == 0,
            random.below(500),
            random.below(500),
            random.below(40),
            random.below(1000),
            1 + random.below(28),
            random.words(words, words + 1),
        );
        if number > 1 && out.len() + record.len() + 2 > size {
            break;
        }
        if number > 1 {
            out.push(',');
        }
        out.push_str(&record);
    }
    out + "]"
}

/// The shape that the chat view reads.
fn inbox(size: usize) -> String {
    let mut random = Random(size as u64 + 1);
    let mut out = String::from(r#"{"conversations":["#);
    for thread in 0u64.. {
        let mut messages = Vec::new();
        for n in 0..1 + random.below(6) {
            messages.push(format!(
                r#"{{"age_s":{},"body":{},"from":"@user{}","id":{},"tokens":{}}}"#,
                random.below(86_400),
                random.words(5, 40),
                random.below(50),
                thread * 100 + n,
                random.below(60),
            ));
        }
        let item = format!(
            r##"{{"in":"#room{thread}","messages":[{}]}}"##,
            messages.join(",")
        );
        if thread > 0 && out.len() + item.len() + 64 > size {
            break;
        }
        if thread > 0 {
            out.push(',');
        }
        out.push_str(&item);
    }
    out + r#"],"left":{"messages":7,"tokens":310}}"#
}

fn selection(format: &str) -> Profile {
    Profile {
        format: format.into(),
        keep: vec!["id".into(), "number".into(), "state".into()],
        ..Profile::default()
    }
}

type Stage = (&'static str, Box<dyn Fn(&str) -> bool>);

/// Each stage says whether it worked, so a broken one cannot look fast.
fn stages() -> Vec<Stage> {
    let view = |profile: Profile, counted: bool| -> Box<dyn Fn(&str) -> bool> {
        Box::new(move |input| {
            if counted {
                engine::render(input, &profile).is_ok()
            } else {
                engine::guarded_unmeasured(input, &profile, None).is_ok()
            }
        })
    };
    let open = Profile {
        wheres: vec!["state=open".into()],
        ..selection("compact")
    };
    vec![
        (
            "read JSON",
            Box::new(|input| engine::extract(input, "/0/number").is_ok()),
        ),
        (
            "count o200k_base",
            Box::new(|input| engine::tokens(input, "o200k_base").is_ok()),
        ),
        (
            "count cl100k_base",
            Box::new(|input| engine::tokens(input, "cl100k_base").is_ok()),
        ),
        ("view compact", view(selection("compact"), false)),
        ("view table", view(selection("table"), false)),
        ("view lines", view(selection("lines"), false)),
        ("view where", view(open, false)),
        ("view auto, counted", view(selection("auto"), true)),
        ("try", Box::new(|input| engine::costs(input).is_ok())),
    ]
}

/// The least and the median time of one call, in nanoseconds.
fn time(run: &dyn Fn(&str) -> bool, input: &str) -> Option<(f64, f64)> {
    let once = |calls: u32| {
        let start = Instant::now();
        let mut worked = true;
        for _ in 0..calls {
            worked &= black_box(run(black_box(input)));
        }
        worked.then(|| start.elapsed())
    };
    // Enough calls in a sample that the clock is not what gets measured.
    let mut calls = 1;
    while once(calls)? < Duration::from_millis(8) && calls < 1 << 20 {
        calls *= 2;
    }
    let mut samples = Vec::new();
    for _ in 0..15 {
        samples.push(once(calls)?.as_secs_f64() * 1e9 / f64::from(calls));
    }
    samples.sort_by(f64::total_cmp);
    Some((*samples.first()?, *samples.get(samples.len() / 2)?))
}

fn kept(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("stages-{name}.tsv"))
}

fn main() -> ExitCode {
    let (mut save, mut against, mut words) = (None, None, Vec::new());
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--save" => save = args.next(),
            "--against" => against = args.next(),
            // Cargo adds this one.
            "--bench" => {}
            word => words.push(word.to_owned()),
        }
    }
    let before = match against
        .as_deref()
        .map(|name| fs::read_to_string(kept(name)))
    {
        Some(Ok(text)) => text,
        Some(Err(_)) => {
            eprintln!("Nothing is kept under that name. Run with --save NAME first.");
            return ExitCode::FAILURE;
        }
        None => String::new(),
    };
    let before = |name: &str| {
        let line = before.lines().find_map(|line| line.strip_prefix(name));
        line.and_then(|rest| rest.trim().parse::<f64>().ok())
    };
    let inputs = [
        ("1KB", records(1 << 10), inbox(1 << 10)),
        ("1MB", records(1 << 20), inbox(1 << 20)),
    ];
    let chat = Profile {
        format: "chat".into(),
        ..Profile::default()
    };
    let mut all = stages();
    all.push((
        "view chat",
        Box::new(move |input| engine::guarded_unmeasured(input, &chat, None).is_ok()),
    ));
    println!(
        "{:28} {:>12} {:>8} {:>9}  {}",
        "stage", "least", "spread", "MB/s", "against"
    );
    let mut lines = String::new();
    for (size, records, inbox) in &inputs {
        for (stage, run) in &all {
            let name = format!("{stage}, {size}");
            if !words.iter().all(|word| name.contains(word.as_str())) {
                continue;
            }
            let input = if *stage == "view chat" {
                inbox
            } else {
                records
            };
            let Some((least, median)) = time(run, input) else {
                eprintln!("{name}: the stage failed on its input.");
                return ExitCode::FAILURE;
            };
            let unit = if least < 1e6 {
                format!("{:.1} µs", least / 1e3)
            } else {
                format!("{:.2} ms", least / 1e6)
            };
            let change = before(&format!("{name}\t"))
                .map_or(String::new(), |old| format!("{:.2}x", least / old));
            println!(
                "{name:28} {unit:>12} {:>7.0}% {:>9.1}  {change}",
                (median - least) / least * 100.0,
                input.len() as f64 / least * 1e3,
            );
            lines.push_str(&format!("{name}\t{least:.0}\n"));
        }
    }
    if let Some(name) = save
        && fs::write(kept(&name), lines).is_err()
    {
        eprintln!("Unable to keep the numbers.");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
