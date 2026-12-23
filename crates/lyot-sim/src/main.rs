//! One Tear step is one group of editors working from the same profile version.
#![forbid(unsafe_code)]

use lyot::{
    engine::Profile,
    store::{Named, Store},
};
use serde::{Deserialize, Serialize};
use std::{
    cell::Cell,
    env, io,
    sync::{
        Barrier,
        atomic::{AtomicU64, Ordering},
    },
    thread,
};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World, serve_tests};

const SOURCE: &str = "ci.checks";
const BUG: &str = "omit-expected";
const RULE: &str = "OneAppendPerBase";
const STORE: &str = "profiles";
const CONFLICT: &str = "Profile conflict. Reload the latest version and reapply your changes.";

#[derive(Clone, Copy, Deserialize, Serialize)]
enum Edit {
    Title,
    Status,
    Duration,
}

#[derive(Default)]
struct Trial {
    workspace: String,
    committed: Vec<Named>,
    attempts: usize,
    successes: usize,
    covered: Cell<bool>,
    planted: bool,
}

fn storage(message: impl Into<String>) -> Failure {
    Failure::assert("Storage", message)
}

impl Trial {
    fn open(&self) -> Result<Store, Failure> {
        Store::open(&self.workspace).map_err(storage)
    }

    fn race(&mut self, edits: &[Edit]) -> Result<Vec<()>, Failure> {
        let base = self.committed.last().map_or(0, |row| row.version);
        let mut writers = Vec::new();
        for (id, edit) in edits.iter().enumerate() {
            let db = self.open()?;
            let seen = db
                .profile(SOURCE)
                .map_err(storage)?
                .map_or(0, |row| row.version);
            if seen != base {
                return Err(Failure::mismatch("ReadHead", base, seen));
            }
            let column = match edit {
                Edit::Title => "title",
                Edit::Status => "status",
                Edit::Duration => "duration",
            };
            let profile = Profile {
                keep: vec![column.into(), format!("editor{id}"), format!("base{seen}")],
                ..Profile::default()
            };
            // Test-only control: use the unconditional Store API instead of
            // passing the editor's observed version to the transaction.
            writers.push((db, profile, (!self.planted).then_some(seen)));
        }

        let start = Barrier::new(writers.len());
        let replies = thread::scope(|scope| {
            let mut handles = Vec::new();
            for (db, profile, expected) in writers {
                let start = &start;
                handles.push(scope.spawn(move || {
                    start.wait();
                    (db.save(SOURCE, &profile, expected), profile)
                }));
            }
            handles
                .into_iter()
                .map(|h| h.join().map_err(|_| storage("writer panicked")))
                .collect::<Result<Vec<_>, _>>()
        })?;

        self.attempts = replies.len();
        self.successes = 0;
        for (reply, sent) in replies {
            match reply {
                Ok(row) if row.source == SOURCE && row.profile == sent => {
                    self.successes += 1;
                    self.committed.push(row);
                }
                Ok(_) => return Err(storage("write acknowledgement changed the profile")),
                Err(e) if e == CONFLICT => (),
                Err(e) => return Err(storage(e)),
            }
        }
        // A winner's identity is intentionally absent from Tear's replay state.
        // Validate the actual winning payload against disk in check().
        self.committed.sort_by_key(|row| row.version);
        Ok(vec![(); self.attempts])
    }
}

struct Wal;

impl Host for Wal {
    type App = Trial;
    type Action = Edit;
    type Reply = ();
    type Snap = (usize, usize, usize);

    fn open(&self, ctx: &HostCtx) -> Result<Trial, Failure> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        Ok(Trial {
            workspace: format!("wal-{}-{id}", std::process::id()),
            planted: ctx.bug.as_deref() == Some(BUG),
            ..Trial::default()
        })
    }

    fn act(&self, app: &mut Trial, edit: Edit, _: &HostCtx) -> Result<(), Failure> {
        app.race(&[edit]).map(|_| ())
    }

    fn round(&self, app: &mut Trial, edits: Vec<Edit>, _: &HostCtx) -> Result<Vec<()>, Failure> {
        app.race(&edits)
    }

    fn observe(&self, app: &Trial, _: &HostCtx) -> Option<Self::Snap> {
        Some((app.attempts, app.successes, app.committed.len()))
    }
}

struct ProfileRace;

impl Test for ProfileRace {
    type State = ();
    type Action = Edit;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "wal".into(),
            max_steps: Some(6),
            concurrency: Some(3), // Also support the saved three-editor update pin.
            bug: Some(BUG.into()),
            hosts: vec![STORE.into()],
            ..TestInfo::default()
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host(STORE, Wal)
    }

    fn state(&self) {}

    fn choices(&self, _: &World<'_, ()>) -> Vec<Choice<Edit>> {
        [Edit::Title, Edit::Status, Edit::Duration]
            .map(Choice::exact)
            .into()
    }

    fn act(&self, world: &mut World<'_, ()>, edit: Edit) -> Result<(), Failure> {
        world.send(STORE, edit);
        Ok(())
    }

    fn check(&self, world: &World<'_, ()>) -> Result<(), Failure> {
        let app = world.app::<Trial>(STORE);
        let disk = app.open()?.versions(SOURCE).map_err(storage)?;
        if disk.len() != app.committed.len()
            || disk
                .iter()
                .rev()
                .zip(&app.committed)
                .enumerate()
                .any(|(i, (row, ack))| {
                    usize::try_from(row.version) != Ok(i + 1)
                        || row.version != ack.version
                        || row.profile != ack.profile
                })
        {
            return Err(storage("reopened history differs from acknowledgements"));
        }
        if app.attempts == 0 {
            return Ok(()); // boot
        }
        if app.successes != 1 {
            if app.planted && app.successes > 1 && app.successes == app.attempts {
                eprintln!("PLANTED_INVARIANT:{RULE}");
            }
            return Err(Failure::assert(
                RULE,
                "expected exactly one append from the shared base",
            ));
        }
        // Count a trial only once, after a real race and a successful reopen.
        if app.attempts > 1 && !app.planted && !app.covered.replace(true) {
            eprintln!("COVERED_INVARIANT:{RULE}");
        }
        Ok(())
    }
}

fn main() -> io::Result<()> {
    let root = env::temp_dir().join("lyot-sim");
    if env::var_os("LYOT_HOME").as_deref() != Some(root.as_os_str()) {
        return Err(io::Error::other(
            "run via tests/sim.sh with disposable storage",
        ));
    }
    serve_tests(vec![Box::new(ProfileRace)])
}
