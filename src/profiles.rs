use crate::{
    args::{Action, Cli, Edit},
    engine::{self, Profile},
    store::{Named, Recommendation, Store},
};
use serde::Serialize;
use std::{collections::BTreeMap, io::Read, path::Path};

fn read_profile(path: &Path) -> Result<Profile, String> {
    let invalid = "Use a regular, readable profile file without symlinks.";
    let file = lyot::os::open_plain(path).map_err(|_| invalid)?;
    let unreadable = "Profile must be readable UTF-8.";
    let mut data = Vec::new();
    file.take(131_073)
        .read_to_end(&mut data)
        .map_err(|_| unreadable)?;
    let large = data.len() > 131_072;
    let data = engine::text(data).ok_or(unreadable)?;
    if large || data.len() > 65536 || !data.trim_start().starts_with('{') {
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
/// The pointer meant by a path in the style of jq or JSONPath, such as
/// $.data.items[*]. Nothing if it steps through every entry of a list on the
/// way, because no single pointer does that.
fn pointer(path: &str) -> Option<String> {
    if path.len() > 200 || path.chars().any(engine::unsafe_char) {
        return None;
    }
    let path = path.strip_prefix('$').unwrap_or(path);
    let path = match path.strip_suffix("[]").or(path.strip_suffix("[*]")) {
        Some(list) => list,
        None => path,
    };
    let mut out = String::new();
    for part in path.trim_matches('.').split('.') {
        let (name, mut rest) = part.split_at(part.find('[').unwrap_or(part.len()));
        let mut steps = vec![name];
        while !rest.is_empty() {
            let (step, more) = rest.strip_prefix('[')?.split_once(']')?;
            steps.push(step.trim_matches(['"', '\'']));
            rest = more;
        }
        for step in steps.into_iter().filter(|s| !s.is_empty()) {
            if step == "*" {
                return None;
            }
            out.push('/');
            out.push_str(&step.replace('~', "~0"));
        }
        if part.contains("[]") {
            return None;
        }
    }
    (!out.is_empty()).then_some(out)
}

/// A pointer without its slash is a habit from jq and JSONPath, so show the one
/// that was meant.
pub fn check_rows(rows: &str) -> Result<(), String> {
    if rows.is_empty() || rows.starts_with('/') {
        return Ok(());
    }
    let meant = pointer(rows).map(|p| format!("\nUse --rows {}", engine::shell(&p)));
    Err(format!("{}{}", engine::NO_SLASH, meant.unwrap_or_default()))
}

pub fn apply(opts: &Cli, mut p: Profile) -> Result<Profile, String> {
    if let Some(path) = &opts.rules {
        p = read_profile(path)?;
    }
    if let Some(input) = opts.input {
        p.input_format = input;
    }
    if let Some(sort) = &opts.sort {
        p.sort = Some(sort.clone());
    }
    p.limit = opts.row_limit.or(p.limit);
    p.count |= opts.count;
    p.keys |= opts.keys;
    p.mixed |= opts.mixed;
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
        check_rows(rows)?;
        p.rows.clone_from(rows);
    }
    if let Some(wheres) = &opts.wheres {
        p.wheres.extend_from_slice(wheres);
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
/// A filter named like a command would save, and then run the command instead.
/// One that an older version saved can still be edited, and used with --source.
pub fn check_new(db: &Store, name: &str) -> Result<(), String> {
    if crate::args::is_command(name) && db.profile(name)?.is_none() {
        return Err(format!(
            "\"{name}\" is a Lyot command. Choose another name, such as {name}-json."
        ));
    }
    Ok(())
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
        } => {
            check_new(db, source)?;
            return db.save_with(source, &Profile::default(), None, note(attribution)?);
        }
        Action::Profile {
            action:
                Edit::Import {
                    source,
                    file,
                    attribution,
                    expected,
                },
        } => {
            check_new(db, source)?;
            return db.save_with(source, &read_profile(file)?, *expected, note(attribution)?);
        }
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
    check_new(db, name)?;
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
            // Saving replaces a list, as --keep does. Using a filter adds to it.
            if u.clear_where || opts.wheres.is_some() {
                p.wheres.clear();
            }
            p = apply(opts, p)?;
            if u.clear_where {
                p.wheres.clear();
            } else if let Some(wheres) = &opts.wheres {
                p.wheres.clone_from(wheres);
            }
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

/// A field to keep, as --keep and lyot add take it.
#[derive(Serialize)]
pub struct Suggestion {
    pub source: String,
    pub field: String,
    /// The lookup that was repeated most, for reference.
    pub path: String,
    pub reads: usize,
}

/// Turn a pointer into one record into the field's name in every record.
fn field(path: &str, rows: &str, chat: bool) -> String {
    let inside = path.strip_prefix(rows).filter(|p| p.starts_with('/'));
    let known = !rows.is_empty() && inside.is_some();
    let steps = inside.unwrap_or(path).split('/').skip(1);
    let steps: Vec<_> = steps
        .map(|s| s.replace("~1", "/").replace("~0", "~"))
        .collect();
    let index = |s: &String| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    // Without a saved --rows, the first index shows where the records are.
    // Messages sit in a list inside another.
    let start = if chat {
        steps.iter().rposition(index)
    } else if known {
        None
    } else {
        steps.iter().position(index)
    };
    let names = |from: usize| -> Vec<_> {
        let steps = steps.iter().skip(from);
        steps.filter(|s| !index(s)).map(String::as_str).collect()
    };
    let mut found = names(start.map_or(0, |i| i + 1));
    if found.is_empty() {
        found = names(0);
    }
    if found.is_empty() {
        path.into()
    } else {
        found.join(".")
    }
}

/// Fields read at least twice, whichever records they were read from.
pub fn suggestions(db: &Store, source: Option<&str>) -> Result<Vec<Suggestion>, String> {
    let mut views: BTreeMap<String, (String, bool)> = BTreeMap::new();
    let mut out: Vec<Suggestion> = Vec::new();
    for item in db.recommendations()? {
        let Recommendation {
            source: name,
            path,
            reads,
        } = item;
        if source.is_some_and(|s| s != name) {
            continue;
        }
        if !views.contains_key(&name) {
            let rows = current(Some(db), &name)?.rows;
            let last = db.list(None, Some(&name), 1)?;
            let chat = last.first().is_some_and(|e| e.format == "chat");
            views.insert(name.clone(), (rows, chat));
        }
        let (rows, chat) = views.get(&name).ok_or("Source not found.")?;
        let field = field(&path, rows, *chat);
        match out
            .iter_mut()
            .find(|s| s.source == name && s.field == field)
        {
            Some(same) => same.reads += reads,
            None => out.push(Suggestion {
                source: name,
                field,
                path,
                reads,
            }),
        }
    }
    out.retain(|s| s.reads >= 2);
    out.sort_by_key(|s| std::cmp::Reverse(s.reads));
    Ok(out)
}

/// The rules that have an option, as a command line.
fn flags(p: &Profile) -> Vec<String> {
    let mut out = Vec::new();
    let mut add = |name: &str, value: String| {
        if value.starts_with('-') {
            out.push(format!("{name}={}", engine::shell(&value)));
        } else if !value.is_empty() {
            out.push(format!("{name} {}", engine::shell(&value)));
        }
    };
    if p.input_format != engine::InputFormat::Auto {
        add("--input", p.input_format.cli_name().into());
    }
    add("--rows", p.rows.clone());
    if let Some(sort) = &p.sort {
        add("--sort", sort.clone());
    }
    if let Some(n) = p.limit {
        add("--limit", n.to_string());
    }
    add("--keep", p.keep.join(","));
    add("--exclude", p.remove.join(","));
    add("--retain", p.retain.join(","));
    for condition in &p.wheres {
        add("--where", condition.clone());
    }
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
    for (flag, on) in [
        ("--count", p.count),
        ("--keys", p.keys),
        ("--mixed", p.mixed),
    ] {
        out.extend(on.then(|| flag.to_owned()));
    }
    out
}

/// The rules as options, so one line shows a filter and can recreate most of it.
fn options(p: &Profile) -> String {
    let mut out = flags(p);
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

/// The filter being typed as a command to copy, with this name or none. Falls
/// back to a placeholder for options that are not safe or short enough to show.
pub fn command(opts: &Cli, name: Option<&str>) -> String {
    let mut out = vec!["lyot".to_owned()];
    out.extend(name.map(engine::shell));
    let plain = |w: &String| crate::valid_name(w);
    let place = "[OPTIONS]".to_owned();
    out.extend(opts.workspace.as_ref().map(|w| match plain(w) {
        true => format!("--workspace {w}"),
        false => place.clone(),
    }));
    for (flag, on) in [
        ("--stateless", opts.stateless),
        ("--json", opts.json),
        ("--stats", opts.stats),
    ] {
        out.extend(on.then(|| flag.to_owned()));
    }
    out.extend(opts.cache_hours.map(|h| format!("--cache-hours {h}")));
    let view = apply(opts, Profile::default()).map(|p| flags(&p).join(" "));
    match view {
        Ok(text) if text.len() <= 1000 => out.extend((!text.is_empty()).then_some(text)),
        _ => out.push(place),
    }
    out.extend(
        opts.save
            .as_ref()
            .filter(|n| plain(n))
            .map(|n| format!("--save {n}")),
    );
    out.join(" ")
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

pub fn list_table(list: &[Named]) -> String {
    if list.is_empty() {
        return "No saved profiles in this workspace.".into();
    }
    let width = list.iter().map(|n| n.source.len()).max().unwrap_or(0);
    list.iter()
        .map(|n| {
            format!(
                "{:<width$}  v{:<3} {}",
                n.source,
                n.version,
                options(&n.profile)
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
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

#[cfg(test)]
mod tests {
    use super::field;

    #[test]
    fn a_pointer_into_one_record_names_the_field() {
        for (path, rows, chat, name) in [
            ("/orders/1/courier_note", "", false, "courier_note"),
            ("/orders/1/courier_note", "/orders", false, "courier_note"),
            ("/orders/1/items/0/sku", "", false, "items.sku"),
            ("/a/0/b/1/c", "/a/0/b", false, "c"),
            ("/1/user/login", "", false, "user.login"),
            ("/orders/1", "", false, "orders"),
            ("/ordersx/total", "/orders", false, "ordersx.total"),
            ("/total", "/orders", false, "total"),
            ("/meta/a~1b~0c", "", false, "meta.a/b~c"),
            ("/conversations/0/messages/0/id", "", true, "id"),
            ("/0", "", false, "/0"),
        ] {
            assert_eq!(field(path, rows, chat), name, "{path} in {rows:?}");
        }
    }
}
