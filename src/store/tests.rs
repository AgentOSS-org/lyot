use super::*;
use std::{
    fs,
    sync::{Arc, Barrier},
};
pub(super) fn tempdir() -> std::io::Result<tempfile::TempDir> {
    let mut dir = tempfile::Builder::new();
    dir.prefix("lyot-");
    // On Windows the folder inherits a private access list from the profile.
    #[cfg(unix)]
    dir.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
    dir.tempdir()
}
#[cfg(unix)]
fn mode(path: impl AsRef<Path>) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn fixture() -> Output {
    Output {
        text: "filtered sample".into(),
        format: "compact".into(),
        input_format: "JSON",
        input_tokens: 30,
        output_tokens: 9,
        fields: vec!["privatePath".into()],
        omitted: vec!["omittedPath".into()],
        notes: vec!["sample".into()],
        warnings: Vec::new(),
    }
}

#[test]
fn fresh_and_restart() {
    let dir = tempdir().unwrap();
    let home = dir.path().join("state");
    let store = Store::open_at(&home, "demo").unwrap();
    assert_eq!(store.settings().unwrap().retention_hours, 0);
    assert_eq!(store.settings().unwrap().max_entries, 500);
    assert_eq!(store.stats().unwrap().runs, 0);
    let item = store
        .record(
            "checks",
            r#"{"body":"secretcanaryhere"}"#,
            &fixture(),
            &Profile::default(),
            None,
        )
        .unwrap();
    assert!(!item.cached);
    assert!(store.get(&item.id, false).is_err());
    assert_eq!(store.list(Some("checks"), None, 1).unwrap().len(), 1);
    assert!(
        store
            .list(Some("secretcanaryhere"), None, 3)
            .unwrap()
            .is_empty()
    );
    let files = fs::read_dir(&home).unwrap();
    for path in files.map(|p| p.unwrap().path()) {
        #[cfg(unix)]
        assert_eq!(mode(&path), 0o600);
        let data = fs::read(path).unwrap();
        for key in [
            "secretcanaryhere",
            "filtered sample",
            "privatePath",
            "omittedPath",
        ] {
            assert!(!data.windows(key.len()).any(|w| w == key.as_bytes()));
        }
    }
    drop(store);
    let reopened = Store::open_at(&home, "demo").unwrap();
    assert_eq!(reopened.list(None, None, 3).unwrap()[0].id, item.id);
    assert_eq!(reopened.stats().unwrap().input_tokens, 30);
    assert_eq!(reopened.stats().unwrap().output_tokens, 9);
    #[cfg(unix)]
    assert_eq!(mode(&home), 0o700);
}

#[test]
fn search_and_delete() {
    let dir = tempdir().unwrap();
    let store = Store::open_at(dir.path(), "demo").unwrap();
    let p = Profile::default();
    let row = store
        .record(
            "inbox.test",
            r#"{"body":"Connection refused"}"#,
            &fixture(),
            &p,
            Some(3),
        )
        .unwrap();
    let other = store
        .record("another", r#"{"body":"complete"}"#, &fixture(), &p, Some(1))
        .unwrap();
    assert!(row.cached);
    assert!(other.cached);
    assert_eq!(store.stats().unwrap().cached, 2);
    assert_eq!(
        store.list(Some("connection refused"), None, 5).unwrap()[0].id,
        row.id
    );
    assert!(
        store
            .list(Some("refused"), Some("another"), 5)
            .unwrap()
            .is_empty()
    );
    assert_eq!(store.list(Some("INBOX"), None, 5).unwrap()[0].id, row.id);
    for text in [
        "connection OR complete",
        "x' OR 1=1 --",
        "x\" OR complete",
        "---",
        "x\"*",
        "*",
        "(",
        "near(x)",
    ] {
        assert!(store.list(Some(text), None, 5).unwrap().is_empty());
    }
    let saved = store.get(&row.id, true).unwrap();
    assert_eq!(saved.entry.reads, 1);
    assert_eq!(saved.input, r#"{"body":"Connection refused"}"#);
    assert_eq!(saved.output.text, fixture().text);
    assert_eq!(saved.profile, p);
    assert_eq!(store.get(&row.id, false).unwrap().entry.reads, 1);
    store.delete(&row.id).unwrap();
    assert!(store.get(&row.id, false).is_err());
    assert!(store.delete(&row.id).is_err());
    assert!(store.list(Some("connection"), None, 5).unwrap().is_empty());
    assert_eq!(store.list(None, None, 1).unwrap()[0].id, other.id);
}

#[test]
fn expiry_and_retention_changes() {
    let dir = tempdir().unwrap();
    let mut s = Store::open_at(dir.path(), "example").unwrap();
    let profile = Profile::default();
    let out = fixture();
    s.clock = Some(10_000);
    s.configure(4, 10).unwrap();
    let short = s
        .record("source", "cacheable", &out, &profile, Some(1))
        .unwrap();
    let long = s
        .record("source", "retained", &out, &profile, None)
        .unwrap();
    let off = s
        .record("source", "uncached", &out, &profile, Some(0))
        .unwrap();
    assert!(!off.cached);
    assert_eq!(s.stats().unwrap().cached, 2);
    s.clock = Some(13_599);
    assert!(s.get(&short.id, true).is_ok());
    s.clock = Some(13_600);
    assert!(s.get(&short.id, false).is_err());
    assert!(s.list(Some("cacheable"), None, 3).unwrap().is_empty());
    assert_eq!(s.list(None, None, 3).unwrap()[2].reads, 1);
    assert!(s.get(&long.id, false).is_ok());
    s.configure(720, 10).unwrap();
    s.clock = Some(24_400);
    assert_eq!(s.stats().unwrap().cached, 0);
    s.clock = Some(25_000);
    s.record("source", "later", &out, &profile, None).unwrap();
    s.clock = Some(28_600);
    s.configure(1, 10).unwrap();
    assert_eq!(s.stats().unwrap().cached, 0);
    s.record("source", "final", &out, &profile, None).unwrap();
    s.configure(0, 10).unwrap();
    assert_eq!(s.stats().unwrap().cached, 0);
    assert_eq!(s.stats().unwrap().runs, 5);
    assert_eq!(
        s.db.query_row("SELECT COUNT(*) FROM payload", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn workspace_isolation_pruning_and_clear() {
    let dir = tempdir().unwrap();
    let one = Store::open_at(dir.path(), "dev").unwrap();
    let two = Store::open_at(dir.path(), "prod").unwrap();
    let profile = Profile::default();
    one.configure(2, 2).unwrap();
    one.save("source", &profile, None).unwrap();
    let old = one
        .record("source", "first", &fixture(), &profile, None)
        .unwrap();
    one.record("source", "second", &fixture(), &profile, None)
        .unwrap();
    let fresh = one
        .record("source", "third", &fixture(), &profile, None)
        .unwrap();
    assert!(one.get(&old.id, false).is_err());
    assert!(one.list(Some("first"), None, 10).unwrap().is_empty());
    assert_eq!(one.stats().unwrap().runs, 2);
    assert_eq!(one.list(None, None, 10).unwrap()[0].id, fresh.id);
    assert!(two.list(Some("third"), None, 10).unwrap().is_empty());
    assert_eq!(two.stats().unwrap().runs, 0);
    assert_eq!(two.settings().unwrap().retention_hours, 0);
    assert!(two.profiles().unwrap().is_empty());
    assert!(two.get(&fresh.id, true).is_err());
    assert!(two.delete(&fresh.id).is_err());
    two.clear().unwrap();
    one.configure(1, 1).unwrap();
    assert_eq!(one.stats().unwrap().runs, 1);
    assert_eq!(one.get(&fresh.id, false).unwrap().entry.reads, 0);
    one.clear().unwrap();
    assert_eq!(one.stats().unwrap().runs, 0);
    assert_eq!(one.profiles().unwrap().len(), 1);
    assert_eq!(one.settings().unwrap().max_entries, 1);
    one.record("source", "reused row number", &fixture(), &profile, None)
        .unwrap();
    assert!(one.list(Some("third"), None, 10).unwrap().is_empty());
    assert_eq!(one.list(Some("reused row"), None, 10).unwrap().len(), 1);
}

#[test]
fn source_versions_undo_without_aba() {
    let dir = tempdir().unwrap();
    let s = Store::open_at(dir.path(), "test").unwrap();
    let a = Profile {
        format: "compact".into(),
        ..Profile::default()
    };
    let b = Profile {
        format: "lines".into(),
        ..Profile::default()
    };
    assert!(s.profile("build").unwrap().is_none());
    assert!(s.save("build", &a, Some(4)).is_err());
    assert_eq!(s.save("build", &a, Some(0)).unwrap().version, 1);
    assert!(s.save("build", &a, Some(0)).is_err());
    s.save("build", &b, Some(1)).unwrap();
    assert_eq!(s.reset("build").unwrap().profile, Profile::default());
    assert_eq!(s.undo("build").unwrap().profile, b);
    let again = s.undo("build").unwrap();
    assert_eq!(again.version, 5);
    assert_eq!(again.profile, a);
    assert!(s.save("build", &b, Some(1)).is_err());
    assert_eq!(s.undo("build").unwrap().profile, Profile::default());
    assert!(s.undo("build").is_err());
    let list = s.versions("build").unwrap();
    assert_eq!(list.len(), 6);
    assert_eq!(list[0].version, 6);
    for _ in 0..35 {
        s.save("lint", &a, None).unwrap();
    }
    let history = s.versions("lint").unwrap();
    assert_eq!(history.len(), 32);
    assert_eq!(history[31].version, 4);
    let names = s.profiles().unwrap();
    assert_eq!(names.len(), 2);
    assert_eq!(names[0].source, "build");
    assert_eq!(names[1].version, 35);
}

#[test]
fn multiple_writers_cannot_both_overwrite_a_version() {
    let dir = tempdir().unwrap();
    let base = Store::open_at(dir.path(), "demo").unwrap();
    base.save("shared", &Profile::default(), Some(0)).unwrap();
    let ready = Arc::new(Barrier::new(4));
    let results = std::thread::scope(|tasks| {
        let mut handles = Vec::new();
        for i in 0..4 {
            let start = Arc::clone(&ready);
            let path = dir.path();
            handles.push(tasks.spawn(move || {
                start.wait();
                let db = Store::open_at(path, "demo").unwrap();
                let p = Profile {
                    max_tokens: Some(100 + i),
                    ..Profile::default()
                };
                db.record("shared", "sample", &fixture(), &p, Some(1))
                    .unwrap();
                // A save between another thread's read and record is a
                // conflict too. Only the saves may race here.
                start.wait();
                db.save("shared", &p, Some(1))
            }));
        }
        handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .collect::<Vec<_>>()
    });
    let writes = results.iter().filter(|r| r.is_ok()).count();
    assert_eq!(writes, 1);
    for err in results.into_iter().filter_map(std::result::Result::err) {
        assert!(err.contains("conflict"));
    }
    assert_eq!(base.profile("shared").unwrap().unwrap().version, 2);
    assert_eq!(base.stats().unwrap().runs, 4);
}

#[test]
fn failed_insert_rolls_back_cache_and_metadata_together() {
    let dir = tempdir().unwrap();
    let s = Store::open_at(dir.path(), "demo").unwrap();
    s.configure(2, 1).unwrap();
    let original = s
        .record("source", "first", &fixture(), &Profile::default(), None)
        .unwrap();
    // Force SQLITE_FULL as SQLite writes the payload, after evicting the
    // previous entry inside the same transaction. No actual disk is filled.
    let page_count: i64 =
        s.db.query_row("PRAGMA page_count", [], |r| r.get(0))
            .unwrap();
    s.db.pragma_update(None, "max_page_count", page_count)
        .unwrap();
    let error = s
        .record(
            "source",
            &"next ".repeat(50_000),
            &fixture(),
            &Profile::default(),
            None,
        )
        .unwrap_err();
    assert!(error.contains("full"), "{error}");
    assert_eq!(s.stats().unwrap().runs, 1);
    assert_eq!(s.get(&original.id, false).unwrap().input, "first");
}

#[test]
fn reject_insecure_state_and_external_databases() {
    let dir = tempdir().unwrap();
    let parent = dir.path();
    let db = parent.join("demo.sqlite3");
    for invalid in [
        "..",
        "../state",
        "x/y",
        "whatever:db",
        "",
        "hidden\0",
        "_test",
    ] {
        assert!(Store::open_at(parent, invalid).is_err());
    }
    assert!(Store::open_at(Path::new("relative"), "test").is_err());
    let unrelated = Connection::open(&db).unwrap();
    #[cfg(unix)]
    set_mode(&db, 0o600);
    unrelated
        .execute_batch("CREATE TABLE mine(x INTEGER);INSERT INTO mine VALUES(73);")
        .unwrap();
    let error = Store::open_at(parent, "demo").err().unwrap();
    assert!(error.contains("Unknown workspace database"), "{error}");
    assert_eq!(
        unrelated
            .query_row("SELECT x FROM mine", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        73
    );
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[cfg(unix)]
#[test]
fn reject_links_and_open_permissions() {
    use std::os::unix::fs::symlink;
    let dir = tempdir().unwrap();
    let parent = dir.path();
    let db = parent.join("demo.sqlite3");
    let alias = parent.join("alias");
    symlink(parent, &alias).unwrap();
    assert!(Store::open_at(&alias.join("new"), "demo").is_err());
    assert!(!parent.join("new").exists());
    let target = parent.join("other");
    fs::write(&target, b"private").unwrap();
    set_mode(&target, 0o600);
    symlink(&target, &db).unwrap();
    assert!(Store::open_at(parent, "demo").is_err());
    fs::remove_file(&db).unwrap();
    fs::hard_link(&target, &db).unwrap();
    assert!(Store::open_at(parent, "demo").is_err());
    fs::remove_file(&db).unwrap();
    let sidecar = parent.join("demo.sqlite3-wal");
    symlink(&target, &sidecar).unwrap();
    assert!(Store::open_at(parent, "demo").is_err());
    assert_eq!(fs::read_to_string(&target).unwrap(), "private");
    fs::remove_file(sidecar).unwrap();
    set_mode(&db, 0o644);
    assert!(Store::open_at(parent, "demo").is_err());
    set_mode(&db, 0o600);
    assert!(Store::open_at(parent, "demo").is_ok());
    set_mode(parent, 0o755);
    assert!(Store::open_at(parent, "other").is_err());
}

#[test]
fn input_limits_and_metadata_are_safe() {
    let dir = tempdir().unwrap();
    let db = Store::open_at(dir.path(), "test").unwrap();
    for (hours, limit) in [(721, 1), (24, 0), (0, 10001)] {
        assert!(db.configure(hours, limit).is_err());
    }
    let invalid = "\x1b[31msecret\n";
    let error = db
        .record(invalid, "text", &fixture(), &Profile::default(), None)
        .unwrap_err();
    assert!(!error.contains("secret"));
    assert!(
        db.record("valid", "text", &fixture(), &Profile::default(), Some(721))
            .is_err()
    );
    assert!(
        db.record(
            "valid",
            &"x".repeat(crate::engine::INPUT_LIMIT + 1),
            &fixture(),
            &Profile::default(),
            Some(1)
        )
        .is_err()
    );
    assert!(db.list(Some(&"a".repeat(513)), None, 5).is_err());
    assert!(db.list(None, None, 10001).is_err());
    assert!(db.list(None, None, 0).is_err());
    assert!(db.get("bad-id", false).is_err());
    assert_eq!(db.stats().unwrap().runs, 0);
    assert_eq!(db.settings().unwrap().max_entries, 500);
}

#[test]
fn fresh_concurrent_connections() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("state");
    let start = Barrier::new(6);
    std::thread::scope(|tasks| {
        for _ in 0..6 {
            tasks.spawn(|| {
                start.wait();
                let db = Store::open_at(&path, "demo").unwrap();
                db.record("job", "sample", &fixture(), &Profile::default(), None)
                    .unwrap();
            });
        }
    });
    assert_eq!(
        Store::open_at(&path, "demo").unwrap().stats().unwrap().runs,
        6
    );
}

/// Opening looks at an existing database before it takes the setup lock. That look must not
/// get in the way of whoever is still turning the new file into a database.
#[test]
fn many_first_opens_at_once_all_succeed() {
    for _ in 0..5 {
        let dir = tempdir().unwrap();
        let path = dir.path().join("state");
        let start = Barrier::new(12);
        std::thread::scope(|tasks| {
            for _ in 0..12 {
                tasks.spawn(|| {
                    start.wait();
                    Store::open_at(&path, "demo").unwrap();
                });
            }
        });
    }
}

#[test]
fn field_lookups_follow_retained_responses_only() {
    let dir = tempdir().unwrap();
    let mut db = Store::open_at(dir.path(), "lookup").unwrap();
    db.clock = Some(3000);
    let p = Profile::default();
    let out = fixture();
    let example = r#"{"item":{"build": "OK"}}"#;
    let path = "/item/build";
    let metadata = db.record("ci", example, &out, &p, None).unwrap();
    assert!(db.lookup(&metadata.id, path).is_err());
    let a = db.record("ci", example, &out, &p, Some(1)).unwrap();
    let b = db.record("ci", example, &out, &p, Some(2)).unwrap();
    let c = db.record("other", example, &out, &p, Some(3)).unwrap();
    for invalid in ["", "build", "/a~3b", "/a\n", "/a\u{202e}"] {
        assert!(db.lookup(&a.id, invalid).is_err());
    }
    assert_eq!(db.get(&a.id, false).unwrap().entry.reads, 0);
    db.lookup(&a.id, path).unwrap();
    db.lookup(&b.id, path).unwrap();
    db.lookup(&b.id, path).unwrap();
    db.lookup(&c.id, path).unwrap();
    assert_eq!(db.get(&a.id, false).unwrap().entry.reads, 1);
    assert_eq!(db.get(&b.id, false).unwrap().entry.reads, 2);
    let rows = db.recommendations().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].source, "ci");
    assert_eq!(rows[0].reads, 3);
    assert_eq!(rows[0].path, path);
    db.clock = Some(6600);
    assert!(db.lookup(&a.id, path).is_err());
    assert_eq!(db.list(None, Some("ci"), 3).unwrap()[1].reads, 1);
    assert_eq!(db.recommendations().unwrap()[0].reads, 2);
    db.delete(&b.id).unwrap();
    assert_eq!(db.recommendations().unwrap().len(), 1);
    db.configure(0, 100).unwrap();
    assert!(db.recommendations().unwrap().is_empty());
    assert_eq!(
        db.db
            .query_row("SELECT COUNT(*) FROM lookups", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn cache_quota_evicts_payload_and_paths_before_metadata() {
    let dir = tempdir().unwrap();
    let db = Store::open_at(dir.path(), "quota").unwrap();
    let p = Profile::default();
    db.configure(24, 10).unwrap();
    let first = db.record("api", "first", &fixture(), &p, None).unwrap();
    db.lookup(&first.id, "/name").unwrap();
    // Force the byte threshold without allocating a 64 MiB fixture.
    db.db
        .execute("UPDATE events SET bytes=67108864", [])
        .unwrap();
    let next = db.record("api", "next", &fixture(), &p, None).unwrap();
    assert!(db.get(&first.id, false).is_err());
    assert!(db.recommendations().unwrap().is_empty());
    assert_eq!(db.stats().unwrap().runs, 2);
    assert_eq!(db.stats().unwrap().cached, 1);
    assert_eq!(db.get(&next.id, false).unwrap().input, "next");
}

#[test]
fn fail_closed_on_newer_schema_and_corrupt_data() {
    let dir = tempdir().unwrap();
    let db = Store::open_at(dir.path(), "skew").unwrap();
    db.db.execute_batch("PRAGMA user_version=3").unwrap();
    drop(db);
    let file = dir.path().join("skew.sqlite3");
    let before = fs::read(&file).unwrap();
    assert!(Store::open_at(dir.path(), "skew").is_err());
    assert_eq!(fs::read(&file).unwrap(), before);
    fs::write(&file, b"do-not-replace-this").unwrap();
    assert!(Store::open_at(dir.path(), "skew").is_err());
    assert_eq!(fs::read(&file).unwrap(), b"do-not-replace-this");
}

#[test]
fn count_only_change_preserves_per_run_deadlines() {
    let dir = tempdir().unwrap();
    let mut db = Store::open_at(dir.path(), "resize").unwrap();
    db.clock = Some(100);
    let p = Profile::default();
    let old = db.record("api", "first", &fixture(), &p, Some(4)).unwrap();
    let keep = db.record("api", "latest", &fixture(), &p, Some(4)).unwrap();
    assert!(db.resize_history(0).is_err());
    assert_eq!(db.stats().unwrap().cached, 2);
    let settings = db.resize_history(1).unwrap();
    assert_eq!(settings.max_entries, 1);
    assert_eq!(settings.retention_hours, 0);
    assert!(db.get(&old.id, false).is_err());
    assert_eq!(db.get(&keep.id, false).unwrap().input, "latest");
    db.configure(1, 3).unwrap();
    let longer = db.record("api", "longer", &fixture(), &p, Some(5)).unwrap();
    db.clock = Some(100 + 3600);
    assert_eq!(db.resize_history(2).unwrap().retention_hours, 1);
    assert!(db.get(&keep.id, false).is_err());
    assert_eq!(db.get(&longer.id, false).unwrap().input, "longer");
    db.clock = Some(100 + 5 * 3600);
    assert!(db.get(&longer.id, false).is_err());
}

#[test]
fn format_counters_accumulate_and_reset_cleanly() {
    let dir = tempdir().unwrap();
    let store = Store::open_at(&dir.path().join("state"), "demo").unwrap();
    let xml_out = Output {
        input_format: "XML",
        input_tokens: 4000,
        output_tokens: 120,
        ..fixture()
    };
    let yaml_out = Output {
        input_format: "YAML",
        input_tokens: 2000,
        output_tokens: 80,
        ..fixture()
    };
    store
        .record("junit", "<t/>", &xml_out, &Profile::default(), None)
        .unwrap();
    store
        .record("pods", "a: 1", &yaml_out, &Profile::default(), None)
        .unwrap();
    let recap = store.recap().unwrap();
    assert_eq!(recap.all.calls, 2);
    assert_eq!(recap.all.saved(), 5800);
    assert_eq!(recap.formats.len(), 2);
    assert_eq!(recap.formats[0].format, "XML");
    assert_eq!(recap.formats[1].format, "YAML");
    store.reset_usage().unwrap();
    assert!(store.recap().unwrap().formats.is_empty());
}

#[test]
fn guards_detect_stale_writers_and_never_reuse_ids() {
    use crate::engine::contract::Shape;
    let home = tempdir().unwrap();
    let db = Store::open_at(home.path(), "isolated").unwrap();
    let second = Store::open_at(home.path(), "isolated").unwrap();
    let shape = Shape::inspect(r#"{"name":"value"}"#).unwrap();
    let p = Profile::default();
    db.save("ci", &p, None).unwrap();
    let old = db.snapshot("ci").unwrap().stamp();
    second
        .install_guard("ci", old, &shape, None, serde_json::json!({}))
        .unwrap();
    let now = db.snapshot("ci").unwrap().stamp();
    assert!(
        db.record_checked("ci", "{}", &fixture(), &p, None, old)
            .is_err()
    );
    assert_eq!(db.stats().unwrap().runs, 0);
    second.forget_guards("ci", now.guard).unwrap();
    second
        .install_guard("ci", old, &shape, None, serde_json::json!({}))
        .unwrap();
    assert_ne!(db.snapshot("ci").unwrap().stamp(), now);
    assert!(db.forget_guards("ci", now.guard).is_err());
    let stamp = db.snapshot("ci").unwrap().stamp();
    second.save("ci", &p, None).unwrap();
    assert!(
        db.record_checked("ci", "{}", &fixture(), &p, None, stamp)
            .is_err()
    );
}

#[test]
fn failed_paired_profile_insert_rolls_back_schema() {
    use crate::engine::contract::Shape;
    let home = tempdir().unwrap();
    let db = Store::open_at(home.path(), "one").unwrap();
    let shape = Shape::inspect(r#"{"name":"value"}"#).unwrap();
    db.save("ci", &Profile::default(), None).unwrap();
    let initial = db.snapshot("ci").unwrap().stamp();
    db.install_guard("ci", initial, &shape, None, serde_json::json!({}))
        .unwrap();
    let seen = db.snapshot("ci").unwrap().stamp();
    let invalid = Profile {
        format: "bad".into(),
        ..Profile::default()
    };
    assert!(
        db.install_guard("ci", seen, &shape, Some(&invalid), serde_json::json!({}))
            .is_err()
    );
    assert_eq!(db.snapshot("ci").unwrap().stamp(), seen);
    assert_eq!(db.guard_history("ci").unwrap().as_array().unwrap().len(), 1);
}

#[test]
fn opening_takes_the_write_lock_only_to_create_or_sweep() {
    let dir = tempdir().unwrap();
    let home = dir.path().join("state");
    let store = Store::open_at(&home, "demo").unwrap();
    store.save("checks", &Profile::default(), Some(0)).unwrap();
    store
        .record("checks", "{}", &fixture(), &Profile::default(), Some(1))
        .unwrap();
    let writer = Store::open_at(&home, "demo").unwrap();
    let count = |table: &str| -> i64 {
        writer
            .db
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    };
    writer.db.execute_batch("BEGIN IMMEDIATE").unwrap();
    let started = std::time::Instant::now();
    let reader = Store::open_at(&home, "demo").unwrap();
    assert_eq!(reader.profile("checks").unwrap().unwrap().version, 1);
    assert_eq!(reader.snapshot("checks").unwrap().stamp().profile, 1);
    assert!(reader.usage("demo", b"{}").is_ok());
    assert!(started.elapsed() < std::time::Duration::from_secs(4));
    drop(reader);
    writer.db.execute_batch("ROLLBACK").unwrap();
    // With a cached response past its time, or a day past the window, opening
    // takes the write lock and removes them.
    writer
        .db
        .execute_batch(
            "UPDATE events SET expires=1;
             INSERT INTO usage_days VALUES('old',0,1,1,1);",
        )
        .unwrap();
    assert_eq!(count("payload"), 1);
    assert_eq!(count("usage_days"), 2);
    drop(Store::open_at(&home, "demo").unwrap());
    assert_eq!(count("payload"), 0);
    assert_eq!(count("usage_days WHERE day=0"), 0);
    assert_eq!(count("usage_days"), 1);
}

fn kept_by_hooks(db: &Store) -> i64 {
    db.db
        .query_row("SELECT count(*) FROM hook_payload", [], |r| r.get(0))
        .unwrap()
}

/// What a hook keeps has no search index, but goes by the same rules as everything else.
#[test]
fn what_a_hook_keeps_ends_like_any_other_run() {
    let dir = tempdir().unwrap();
    let mut db = Store::open_at(dir.path(), "hook").unwrap();
    db.clock = Some(1000);
    let out = fixture();
    let keep = |db: &Store, input: &str, hours| {
        let id = run_id().unwrap();
        let entry = db.record_as(id.clone(), "gh", input, &out, hours).unwrap();
        assert_eq!((entry.id.as_str(), entry.cached), (id.as_str(), hours > 0));
        id
    };
    let first = keep(&db, r#"{"who":"Alice"}"#, 1);
    let second = keep(&db, r#"{"who":"Bob"}"#, 2);
    let counted = keep(&db, r#"{"who":"Carol"}"#, 0);
    let saved = db.get(&first, false).unwrap();
    assert_eq!(saved.input, r#"{"who":"Alice"}"#);
    assert_eq!(saved.output.text, out.text);
    assert!(db.get(&counted, false).is_err());
    assert_eq!(kept_by_hooks(&db), 2);
    // The search reads it all the same, and takes no pattern for one.
    let found = |db: &Store, text: &str| -> Vec<String> {
        let all = db.list(Some(text), None, 10).unwrap();
        all.into_iter().map(|e| e.id).collect()
    };
    assert_eq!(found(&db, "alice"), std::slice::from_ref(&first));
    assert_eq!(found(&db, "%"), Vec::<String>::new());
    db.lookup(&first, "/who").unwrap();

    // After an hour the first one is gone, and its count stays.
    db.clock = Some(1000 + 3601);
    assert!(db.get(&first, false).is_err());
    assert_eq!(db.get(&second, false).unwrap().input, r#"{"who":"Bob"}"#);
    assert_eq!(found(&db, "alice"), Vec::<String>::new());
    assert_eq!((kept_by_hooks(&db), db.stats().unwrap().runs), (1, 3));
    db.delete(&second).unwrap();
    assert_eq!((kept_by_hooks(&db), db.stats().unwrap().runs), (0, 2));
    keep(&db, "{}", 1);
    db.clear().unwrap();
    assert_eq!((kept_by_hooks(&db), db.stats().unwrap().runs), (0, 0));
}

#[test]
fn a_hook_keeps_more_than_a_command_but_not_everything() {
    let dir = tempdir().unwrap();
    let db = Store::open_at(dir.path(), "large").unwrap();
    let out = fixture();
    let large = |bytes: usize| format!("\"{}\"", "x".repeat(bytes - 2));
    let keep = |input: &str| db.record_as(run_id().unwrap(), "gh", input, &out, 1);
    let three = large(3 * 1024 * 1024);
    let p = Profile::default();
    assert!(db.record("gh", &three, &out, &p, Some(1)).is_err());
    let id = keep(&three).unwrap().id;
    assert_eq!(db.get(&id, false).unwrap().input, three);
    assert!(keep(&large(KEPT_IN_HOOK + 1)).is_err());
    // The oldest go when all of it together is too much, and never the newest.
    let most = large(KEPT_IN_HOOK);
    let ids: Vec<String> = (0..9).map(|_| keep(&most).unwrap().id).collect();
    assert!(db.get(&id, false).is_err());
    assert!(db.get(&ids[0], false).is_err());
    assert!(db.get(&ids[8], false).is_ok());
    assert!(kept_by_hooks(&db) < 9);
    // An ID is used once.
    assert!(db.record_as(ids[8].clone(), "gh", "1", &out, 1).is_err());
    assert!(db.record_as("no id".into(), "gh", "1", &out, 1).is_err());
}

/// Older versions know nothing of the table, so the database itself has to clean it up.
#[test]
fn an_older_version_still_forgets_what_a_hook_kept() {
    let dir = tempdir().unwrap();
    let db = Store::open_at(dir.path(), "older").unwrap();
    let out = fixture();
    for sql in [
        "UPDATE events SET expires=NULL",
        "PRAGMA foreign_keys=ON; DELETE FROM events",
    ] {
        db.record_as(run_id().unwrap(), "gh", "{}", &out, 1)
            .unwrap();
        assert_eq!(kept_by_hooks(&db), 1);
        db.db.execute_batch(sql).unwrap();
        assert_eq!(kept_by_hooks(&db), 0, "{sql}");
    }
}

#[test]
fn a_hook_waits_for_the_disk_less_than_a_saved_rule_does() {
    let dir = tempdir().unwrap();
    let db = Store::open_as(dir.path(), "disk", files::Caller::Hook).unwrap();
    let sync = |db: &Store| -> i64 {
        db.db
            .query_row("PRAGMA synchronous", [], |r| r.get(0))
            .unwrap()
    };
    let journal: String = db
        .db
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();
    assert_eq!((journal.as_str(), sync(&db)), ("wal", 1));
    db.save("gh", &Profile::default(), None).unwrap();
    assert_eq!(sync(&db), 2);
}
