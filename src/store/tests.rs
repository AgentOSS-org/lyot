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
fn a_team_identity_is_32_hexadecimal_digits_and_never_changes() {
    let dir = tempdir().unwrap();
    let store = Store::open_at(&dir.path().join("state"), "demo").unwrap();
    let id = "0123456789abcdef0123456789ABCDEF";
    let long = format!("{id}0");
    for wrong in ["", &id[1..], &long, &id.replace('f', "g")] {
        let error = store.check_team("builds", wrong).unwrap_err();
        assert_eq!(error, "Invalid team project identity.", "{wrong}");
    }
    let mut team = Enrollment {
        project: "builds".into(),
        project_id: id.into(),
        port: 1,
        token_file: "token".into(),
        user: "bob".into(),
        role: "reader".into(),
    };
    store.join(&team).unwrap();
    assert!(store.check_team("builds", id).is_ok());
    // Another project with the same name, or the same identity by another
    // name, is not the one this workspace joined.
    let other = "0".repeat(32);
    for (project, id) in [("builds", other.as_str()), ("elsewhere", id)] {
        let error = store.check_team(project, id).unwrap_err();
        assert!(error.contains("identity mismatch"), "{error}");
    }
    team.project_id = other;
    assert!(store.join(&team).is_err());
    assert_eq!(store.enrollment().unwrap().unwrap().project_id, id);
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
             INSERT INTO usage_days VALUES('old',0,1,1,1);
             INSERT INTO pending_days VALUES('c','old',0,1,1,1,1);
             INSERT INTO remote_days VALUES('dev','c','old',0,1,1,1);",
        )
        .unwrap();
    assert_eq!(count("payload"), 1);
    assert_eq!(count("usage_days"), 2);
    drop(Store::open_at(&home, "demo").unwrap());
    assert_eq!(count("payload"), 0);
    for table in ["usage_days", "pending_days", "remote_days"] {
        assert_eq!(count(&format!("{table} WHERE day=0")), 0);
    }
    assert_eq!(count("usage_days"), 1);
}
