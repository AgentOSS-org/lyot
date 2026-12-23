use crate::{
    args::{Action, Cli, Edit},
    engine::{self, Profile},
    store::{Named, Store},
};
use rustix::fs::{self, Mode, OFlags, ResolveFlags};
use std::{fs::File, io::Read, path::Path};

fn read_profile(path: &Path) -> Result<Profile, String> {
    let invalid = "Use a regular, readable profile file without symlinks.";
    let fd = fs::openat2(
        fs::CWD,
        path,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK,
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS,
    )
    .map_err(|_| invalid)?;
    let file = File::from(fd);
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err(invalid.into());
    }
    let mut data = String::new();
    file.take(65537)
        .read_to_string(&mut data)
        .map_err(|_| "Profile must be readable UTF-8.")?;
    if data.len() > 65536 || !data.trim_start().starts_with('{') {
        return Err("Expected a JSON profile object up to 64 KiB.".into());
    }
    let profile: Profile = serde_json::from_str(&data).map_err(|e| {
        format!(
            "Invalid profile at line {}, column {}. Check the fields and types.",
            e.line(),
            e.column()
        )
    })?;
    engine::validate(&profile)?;
    Ok(profile)
}
fn set_format(p: &mut Profile, format: &str) {
    if p.format == "chat" && format != "chat" {
        // Optional chat metadata are message-level selectors, not root keys.
        p.keep.clear();
    }
    p.format = format.to_owned();
}
pub fn apply(opts: &Cli, mut p: Profile) -> Result<Profile, String> {
    if let Some(path) = &opts.rules {
        p = read_profile(path)?;
    }
    if let Some(f) = &opts.format {
        set_format(&mut p, f);
    }
    if let Some(t) = &opts.tokenizer {
        p.tokenizer.clone_from(t);
    }
    if let Some(n) = opts.max_tokens {
        p.max_tokens = Some(n);
    }
    if let Some(keys) = &opts.keep {
        p.keep.clone_from(keys);
        p.remove.clear();
    }
    if let Some(keys) = &opts.exclude {
        p.remove.clone_from(keys);
    }
    if let Some(keys) = &opts.retain {
        p.retain.clone_from(keys);
    }
    if let Some(rows) = &opts.rows {
        p.rows.clone_from(rows);
    }
    if let Some(wheres) = &opts.wheres {
        p.wheres.clone_from(wheres);
    }
    engine::validate(&p)?;
    Ok(p)
}
pub fn current(db: Option<&Store>, source: &str) -> Result<Profile, String> {
    Ok(db
        .map(|d| d.profile(source))
        .transpose()?
        .flatten()
        .map(|n| n.profile)
        .unwrap_or_default())
}
pub fn edit(db: &Store, opts: &Cli, action: &Action) -> Result<Named, String> {
    let note = |a: &crate::args::Attribution| {
        crate::store::agent_note(
            crate::agent_label(a.agent.as_deref())?.as_deref(),
            a.reason.as_deref(),
        )
    };
    let (name, attribution) = match action {
        Action::Undo {
            source,
            attribution,
        }
        | Action::Profile {
            action: Edit::Undo {
                source,
                attribution,
            },
        } => return db.undo_with(source, note(attribution)?),
        Action::Reset {
            source,
            attribution,
        }
        | Action::Profile {
            action: Edit::Reset {
                source,
                attribution,
            },
        } => return db.save_with(source, &Profile::default(), None, note(attribution)?),
        Action::Profile {
            action:
                Edit::Import {
                    source,
                    file,
                    attribution,
                    expected,
                },
        } => return db.save_with(source, &read_profile(file)?, *expected, note(attribution)?),
        Action::Profile {
            action: Edit::Update(u),
        } => (&u.source, &u.attribution),
        Action::Format {
            source,
            attribution,
            ..
        }
        | Action::Add {
            source,
            attribution,
            ..
        }
        | Action::Remove {
            source,
            attribution,
            ..
        }
        | Action::Rename {
            source,
            attribution,
            ..
        }
        | Action::Transform {
            source,
            attribution,
            ..
        } => (source, attribution),
        _ => return Err("Choose a profile edit.".into()),
    };
    let existing = db.profile(name)?;
    let mut expected = existing.as_ref().map_or(0, |n| n.version);
    let mut p = existing.map(|n| n.profile).unwrap_or_default();
    match action {
        Action::Profile {
            action: Edit::Update(u),
        } => {
            if let Some(v) = u.expected {
                expected = v;
            }
            p = apply(opts, p)?;
        }
        Action::Format { view, .. } => set_format(&mut p, view),
        Action::Add { field, .. } => {
            if p == Profile::default()
                && db
                    .list(None, Some(name), 1)?
                    .first()
                    .is_some_and(|e| e.format == "chat")
            {
                p.format = "chat".into();
            }
            if p.format == "chat" && p.keep.is_empty() {
                p.keep = vec!["from".into(), "body".into()];
            }
            let same = |k: &String| engine::bare(k) == engine::bare(field);
            let was_removed = p.remove.iter().any(same);
            p.remove.retain(|k| !same(k));
            if let Some(kept) = p.keep.iter_mut().find(|k| same(k)) {
                // Adding it again with or without ? changes whether it is optional.
                kept.clone_from(field);
            } else if !was_removed || !p.keep.is_empty() {
                if p.keep.is_empty() {
                    return Err("This profile includes all other fields. Use profile update with --keep to switch modes.".into());
                }
                p.keep.push(field.clone());
            }
        }
        Action::Remove { field, .. } => {
            if p.format == "chat" && (p.keep.is_empty() || field == "from" || field == "body") {
                return Err("Chat always includes from and body. Use a custom projection to select different fields.".into());
            }
            let same = |k: &String| engine::bare(k) == engine::bare(field);
            if !p.keep.is_empty() {
                if !p.keep.iter().any(same) {
                    return Err("The field is already excluded.".into());
                }
                if p.keep.len() == 1 {
                    return Err(
                        "Cannot remove the last kept field. Select another using profile update."
                            .into(),
                    );
                }
                p.keep.retain(|k| !same(k));
            } else if !p.remove.iter().any(same) {
                p.remove.push(field.clone());
            }
            p.rename.retain(|k, _| !same(k));
            p.transform.retain(|k, _| !same(k));
        }
        Action::Rename { field, to, .. } => {
            p.rename
                .retain(|k, _| engine::bare(k) != engine::bare(field));
            p.rename.insert(field.clone(), to.clone());
        }
        Action::Transform { field, op, .. } => {
            p.transform
                .retain(|k, _| engine::bare(k) != engine::bare(field));
            p.transform.insert(field.clone(), op.clone());
        }
        _ => return Err("Choose a profile edit.".into()),
    }
    engine::validate(&p)?;
    db.save_with(name, &p, Some(expected), note(attribution)?)
}

/// The rules as options, so one line shows a filter and can recreate most of it.
fn options(p: &Profile) -> String {
    let mut out = Vec::new();
    let mut add = |name: &str, value: String| {
        if !value.is_empty() {
            out.push(format!("{name} {}", engine::shell(&value)));
        }
    };
    add("--rows", p.rows.clone());
    add("--keep", p.keep.join(","));
    add("--exclude", p.remove.join(","));
    add("--retain", p.retain.join(","));
    if p.format != "auto" {
        add("--format", p.format.clone());
    }
    if p.tokenizer != Profile::default().tokenizer {
        add("--tokenizer", p.tokenizer.clone());
    }
    add(
        "--max-tokens",
        p.max_tokens.map(|n| n.to_string()).unwrap_or_default(),
    );
    for (word, rules) in [("renames", &p.rename), ("transforms", &p.transform)] {
        for (field, to) in rules {
            out.push(format!(
                "{word} {} to {}",
                engine::shell(field),
                engine::shell(to)
            ));
        }
    }
    if out.is_empty() {
        "default view, every field".into()
    } else {
        out.join(" ")
    }
}

/// What changed, for a person or an agent. --json has the complete record.
pub fn saved(n: &Named) -> String {
    let mut text = format!(
        "Saved {} as version {}: {}",
        n.source,
        n.version,
        options(&n.profile)
    );
    // Undoing the first edit leaves a name that prints everything.
    if n.profile == Profile::default() {
        text.push_str(". Nothing is left out until you keep fields again.");
    }
    text
}

pub fn versions(list: &[Named]) -> String {
    let line = |n: &Named| {
        let note = n.provenance.as_ref();
        let text = |key: &str| note.and_then(|v| v[key].as_str());
        let why = match (text("agent"), text("reason")) {
            (Some(agent), Some(reason)) => format!(" ({agent}: {reason})"),
            (None, Some(reason)) => format!(" ({reason})"),
            _ => String::new(),
        };
        format!("{}  {}{why}", n.version, options(&n.profile))
    };
    list.iter().map(line).collect::<Vec<_>>().join("\n")
}
