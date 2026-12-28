//! Fail if a filter starts to do much more work before it begins, or to hold
//! much more memory. Time on a shared machine says little, so this counts
//! what the engine asks the allocator for, and gives the whole program a
//! limit on its address space. Both are the same on a busy machine as on an
//! idle one.
//!
//! The budgets are one and a half times to twice what the engine needs
//! today. If one fails, find out what grew before you raise it:
//! `benches/stages.rs` times each stage and `benches/cli.py` measures whole
//! runs.
#![allow(unsafe_code)] // Only for the allocator that counts, below.

use lyot::engine::{self, Profile};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

/// What one thread asked the allocator for while it was measured.
#[derive(Clone, Copy)]
struct Counts {
    measured: bool,
    calls: usize,
    live: usize,
    peak: usize,
}

/// Where `live` starts, so that giving back a block from before the
/// measurement cannot take it below zero.
const START: usize = 1 << 40;

thread_local! {
    // Each thread counts for itself, so the tests in this file, which run at
    // the same time, do not count each other's work. A value with a constant
    // start and nothing to clean up needs no memory of its own, which is what
    // lets the allocator read it.
    static COUNTS: Cell<Counts> = const {
        Cell::new(Counts {
            measured: false,
            calls: 0,
            live: START,
            peak: START,
        })
    };
}

struct Counting;

impl Counting {
    fn change(with: impl FnOnce(&mut Counts)) {
        let _ = COUNTS.try_with(|cell| {
            let mut counts = cell.get();
            if counts.measured {
                with(&mut counts);
                cell.set(counts);
            }
        });
    }

    fn took(bytes: usize) {
        Self::change(|counts| {
            counts.calls += 1;
            counts.live += bytes;
            counts.peak = counts.peak.max(counts.live);
        });
    }

    fn gave(bytes: usize) {
        Self::change(|counts| counts.live -= bytes);
    }
}

// SAFETY: every request goes to the system allocator unchanged, with the
// layout that the caller gave. This only adds to the counters of the thread.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        Self::took(layout.size());
        // SAFETY: the caller keeps the rules of `alloc` for this layout.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        Self::gave(layout.size());
        // SAFETY: the block came from `System` with this layout, by `alloc` above.
        unsafe { System.dealloc(block, layout) }
    }

    unsafe fn realloc(&self, block: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        Self::gave(layout.size());
        Self::took(size);
        // SAFETY: the block came from `System` with this layout, and the caller
        // keeps the rules of `realloc` for the new size.
        unsafe { System.realloc(block, layout, size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

// The budgets. Each is one and a half times to twice what the engine needs today.
const FILTER_CALLS: usize = 600;
const FILTER_BYTES: usize = 64 * 1024;
const TRY_CALLS: usize = 3000;
const TRY_BYTES: usize = 256 * 1024;
/// A filter of 1 MB of records holds 1.8 to 2.0 times its input today.
const LARGE_SHARE: usize = 300;
const TRY_SHARE: usize = 1200;
const COUNT_CALLS: usize = 200;
const COUNT_BYTES: usize = 256 * 1024;

/// How often the allocator was asked, and the most bytes held at once on top
/// of what was held before.
#[derive(Debug, Clone, Copy)]
struct Used {
    calls: usize,
    peak: usize,
}

fn used<T>(work: impl FnOnce() -> T) -> (T, Used) {
    let fresh = Counts {
        measured: true,
        calls: 0,
        live: START,
        peak: START,
    };
    COUNTS.set(fresh);
    let result = work();
    let counts = COUNTS.replace(Counts {
        measured: false,
        ..fresh
    });
    let used = Used {
        calls: counts.calls,
        peak: counts.peak - START,
    };
    (result, used)
}

/// A list of made-up records of about this size, the same on every run.
fn records(size: usize) -> String {
    let mut out = String::from("[");
    let mut number = 0u64;
    while out.len() + 400 < size || number == 0 {
        let seed = number.wrapping_mul(6_364_136_223_846_793_005) >> 40;
        let body =
            "the build passed on linux and the cache was warm ".repeat(1 + (seed % 9) as usize);
        let comma = if number == 0 { "" } else { "," };
        out += &format!(
            r#"{comma}{{"id":{},"number":{number},"state":"{}","user":{{"login":"user{}","id":{}}},"labels":[{{"name":"bug"}}],"title":"Résumé of run {seed}","body":"{body}"}}"#,
            9_007_199_254_740_993 + number,
            if seed.is_multiple_of(3) {
                "open"
            } else {
                "closed"
            },
            seed % 500,
            seed % 500,
        );
        number += 1;
    }
    out + "]"
}

fn selection(format: &str) -> Profile {
    Profile {
        format: format.into(),
        keep: vec!["id".into(), "number".into(), "state".into()],
        ..Profile::default()
    }
}

/// Budgets that were passed, as lines for a person to read.
#[derive(Debug, Default)]
struct Budgets {
    over: Vec<String>,
}

impl Budgets {
    /// Print with `-- --nocapture` to see how much room each budget has left.
    fn check(&mut self, what: &str, value: usize, budget: usize) {
        println!("{what}: {value} of {budget}");
        if value > budget {
            self.over
                .push(format!("{what}: {value} is over the budget of {budget}"));
        }
    }
}

#[test]
fn a_filter_stays_within_its_budget() {
    let small = records(1024);
    let large = records(1 << 20);
    let auto = selection("auto");
    let mut budgets = Budgets::default();

    // The first filter of a program is the one that an agent waits for. It
    // must not prepare anything that the second one no longer needs, such as
    // tables for counting tokens.
    let (first, cold) = used(|| engine::render(&small, &auto).map(|view| view.output_tokens));
    let (again, warm) = used(|| engine::render(&small, &auto).map(|view| view.output_tokens));
    assert_eq!(first, again);
    assert!(matches!(first, Ok(tokens) if tokens > 10), "{first:?}");
    budgets.check("first filter of 1 KB, calls", cold.calls, warm.calls + 16);
    budgets.check("first filter of 1 KB, bytes", cold.peak, warm.peak + 4096);
    budgets.check("filter of 1 KB, calls", warm.calls, FILTER_CALLS);
    budgets.check("filter of 1 KB, bytes", warm.peak, FILTER_BYTES);

    let (costs, tried) = used(|| engine::costs(&small).map(|costs| costs.input_tokens));
    assert!(matches!(costs, Ok(tokens) if tokens > 100), "{costs:?}");
    budgets.check("try on 1 KB, calls", tried.calls, TRY_CALLS);
    budgets.check("try on 1 KB, bytes", tried.peak, TRY_BYTES);

    // Memory for a large input, in hundredths of the input. The parsed
    // document is most of it.
    let share = |used: Used| used.peak * 100 / large.len();
    for format in ["auto", "compact", "table", "lines"] {
        let profile = selection(format);
        let (counted, with_count) = used(|| engine::render(&large, &profile).is_ok());
        let (plain, without) = used(|| engine::guarded_unmeasured(&large, &profile, None).is_ok());
        assert!(counted && plain, "{format} failed");
        budgets.check(
            &format!("{format} of 1 MB, counted, % of input"),
            share(with_count),
            LARGE_SHARE,
        );
        budgets.check(
            &format!("{format} of 1 MB, not counted, % of input"),
            share(without),
            LARGE_SHARE,
        );
    }
    let (tokens, counting) = used(|| engine::tokens(&large, "o200k_base"));
    assert!(
        matches!(tokens, Ok(tokens) if tokens > 100_000),
        "{tokens:?}"
    );
    budgets.check("counting 1 MB, calls", counting.calls, COUNT_CALLS);
    budgets.check("counting 1 MB, bytes", counting.peak, COUNT_BYTES);
    let (costs, tried) = used(|| engine::costs(&large).is_ok());
    assert!(costs);
    budgets.check("try on 1 MB, % of input", share(tried), TRY_SHARE);

    assert!(budgets.over.is_empty(), "{:#?}", budgets.over);
}

/// The whole program, with a limit on the address space that it may map. The
/// tables that it once built for counting tokens needed about 50 MB more.
#[cfg(target_os = "linux")]
#[test]
fn the_program_fits_a_small_address_space() {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Command, Stdio};

    // Lyot refuses a data folder that other accounts can open.
    let home = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let run = |megabytes: usize, args: &[&str], input: &str| {
        let mut child = Command::new("sh")
            .arg("-c")
            .arg(format!(
                "ulimit -v {} && exec \"$0\" \"$@\"",
                megabytes * 1024
            ))
            .arg(env!("CARGO_BIN_EXE_lyot"))
            .args(args)
            .env("HOME", home.path())
            .env("LYOT_HOME", home.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let input = input.to_owned();
        let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
        let done = child.wait_with_output().unwrap();
        let _ = writer.join();
        (
            done.status.success(),
            String::from_utf8_lossy(&done.stdout).into_owned(),
            String::from_utf8_lossy(&done.stderr).into_owned(),
        )
    };
    let keep = ["--format", "compact", "--keep", "id,state"];
    let small = records(1024);
    for stored in [false, true] {
        let mut args = keep.to_vec();
        if !stored {
            args.push("--stateless");
        }
        let (ok, out, err) = run(48, &args, &small);
        assert!(
            ok && out.starts_with("[{\"id\":9007199254740993,"),
            "{out} {err}"
        );
    }
    let (ok, out, err) = run(48, &["--stateless", "try"], &small);
    assert!(ok && out.contains("body"), "{out} {err}");

    // Eight times the input on top of the program itself.
    let large = records(4 << 20);
    let (ok, out, err) = run(
        48 + 32,
        &[keep.as_slice(), &["--stateless", "--stats"]].concat(),
        &large,
    );
    assert!(ok && out.len() > 100_000 && err.contains("tokens"), "{err}");
    // The limit works: with too little, the same run fails.
    let (ok, _, _) = run(12, &[keep.as_slice(), &["--stateless"]].concat(), &large);
    assert!(!ok, "The limit on address space had no effect.");
}
