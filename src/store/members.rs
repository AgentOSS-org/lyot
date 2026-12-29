//! Who belongs to a team, what each role may do and which browsers are signed
//! in. Rights are read again inside the transaction that uses them.
use super::{
    Checked, Result, Store, files, label,
    password::{self, Hashed},
};
use rand::{RngCore, rngs::OsRng};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;

pub const BAD_TOKEN: &str = "Invalid team token.";
pub const SIGNED_OUT: &str = "Sign in again.";
pub const DENIED: &str = "Permission denied.";
pub const WRONG_PASSWORD: &str = "The current password is incorrect.";
pub const NO_MEMBER: &str = "Unknown member.";
pub const LAST_ADMIN: &str =
    "This is the last active administrator. Make another member an administrator first.";
pub const REVOKED: &str = "This member is revoked. Reactivate the member first.";
pub const EXISTS: &str = "This handle is already a member.";
const NO_CREDENTIAL: &str = "Set a password, issue a CLI token or both.";

/// A browser stays signed in for at most this long.
pub const SESSION_SECONDS: i64 = 12 * 60 * 60;
/// Older sessions of the same member end when another browser signs in.
const SESSIONS: i64 = 16;
/// A SHA-256 digest. A member without a token has a longer random value in
/// its place, which no token can have. Older servers need a value there.
const DIGEST: usize = 32;

/// What each role may do. The service decides by this table and the console shows it.
const ROLES: [(&str, &[&str]); 4] = [
    ("reader", &["view"]),
    ("writer", &["view", "propose"]),
    ("reviewer", &["view", "review", "rollback"]),
    (
        "admin",
        &["view", "propose", "review", "rollback", "members"],
    ),
];
pub(super) fn may(role: &str, right: &str) -> bool {
    ROLES
        .iter()
        .any(|(name, rights)| *name == role && rights.contains(&right))
}

/// What a request presents. The secret never appears in debug output.
pub enum Credential {
    Token(String),
    Session(String),
}
impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Token(_) => "Token(..)",
            Self::Session(_) => "Session(..)",
        })
    }
}
#[derive(Debug)]
pub struct Caller {
    pub credential: Credential,
    /// The member that the client expects to be.
    pub expected: Option<String>,
}
#[derive(Debug, Clone)]
pub struct Principal {
    pub user: String,
    pub role: String,
}
/// A new browser session. The database keeps only a digest of the secret.
pub struct Opened {
    pub secret: String,
    pub who: Principal,
}
impl std::fmt::Debug for Opened {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Opened")
            .field("who", &self.who)
            .finish_non_exhaustive()
    }
}

/// Which handles a change accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    New,
    Any,
    Existing,
}
#[derive(Debug, Default)]
pub struct Change {
    pub role: Option<String>,
    pub password: Option<Hashed>,
    pub issue_token: bool,
    pub revoked: Option<bool>,
}
pub struct Changed {
    pub member: Value,
    /// Shown once. The database keeps only a digest.
    pub token: Option<String>,
}
impl std::fmt::Debug for Changed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Changed")
            .field("member", &self.member)
            .finish_non_exhaustive()
    }
}

fn digest(secret: &str) -> Vec<u8> {
    Sha256::digest(secret.as_bytes()).to_vec()
}
fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    OsRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| "Cannot generate a token.")?;
    Ok(bytes)
}
fn secret() -> Result<String> {
    Ok(random::<32>()?.iter().map(|n| format!("{n:02x}")).collect())
}

/// Add what a database from 0.1.5 or earlier lacks. Its members keep their tokens.
pub(super) fn ensure(store: &Store, home: &Path, project: &str) -> Result<()> {
    let ready = |db: &Connection| -> Result<bool> {
        Ok(db.table_exists(None, c"sessions").checked()?
            && db
                .column_exists(None, c"members", c"password_hash")
                .checked()?)
    };
    if ready(&store.db)? {
        return Ok(());
    }
    // The driver answers column_exists from its cached schema. Only a query
    // sees what another program changed just before this lock.
    let ask = |db: &Connection, question: &str| -> Result<bool> {
        db.query_row(&format!("SELECT EXISTS({question})"), [], |r| r.get(0))
            .checked()
    };
    const CHANGED: &str = "SELECT 1 FROM pragma_table_info('members') WHERE name='password_hash'";
    let mut copy = None;
    let done = store.write(|tx| {
        if !ask(tx, CHANGED)? {
            // A new project has nothing to go back to.
            if ask(tx, "SELECT 1 FROM members")?
                || ask(tx, "SELECT 1 FROM sqlite_schema WHERE name='team_identity'")?
            {
                copy = Some(files::copy(home, project, "before-passwords")?);
            }
            tx.execute_batch(
                "ALTER TABLE members ADD COLUMN password_hash TEXT;
                ALTER TABLE members ADD COLUMN revoked INTEGER NOT NULL DEFAULT 0;
                ALTER TABLE members ADD COLUMN created_at INTEGER;
                ALTER TABLE members ADD COLUMN updated_at INTEGER;",
            )
            .checked()?;
        }
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS sessions(
              token_hash BLOB PRIMARY KEY,
              member TEXT NOT NULL REFERENCES members(name) ON DELETE CASCADE,
              created_at INTEGER NOT NULL,
              expires_at INTEGER NOT NULL,
              via TEXT NOT NULL) STRICT;
            CREATE INDEX IF NOT EXISTS sessions_by_member ON sessions(member);",
        )
        .checked()
    });
    if let Some(name) = copy {
        if done.is_ok() {
            eprintln!(
                "Updated the team database for passwords. A copy from before is in {name}, in the same folder."
            );
        } else if ask(&store.db, CHANGED) == Ok(false) {
            // Nothing changed, so the next attempt makes its own copy.
            let _ = std::fs::remove_file(home.join(name));
        }
    }
    done
}

struct Member {
    name: String,
    role: String,
    digest: Vec<u8>,
    password: Option<String>,
    revoked: bool,
    created: Option<i64>,
    updated: Option<i64>,
}
const COLUMNS: &str = "name,role,digest,password_hash,revoked,created_at,updated_at";
impl Member {
    fn read(r: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            name: r.get(0)?,
            role: r.get(1)?,
            digest: r.get(2)?,
            password: r.get(3)?,
            revoked: r.get(4)?,
            created: r.get(5)?,
            updated: r.get(6)?,
        })
    }
    fn has_token(&self) -> bool {
        self.digest.len() == DIGEST
    }
    fn can_enter(&self) -> bool {
        !self.revoked && (self.password.is_some() || self.has_token())
    }
    fn administers(&self) -> bool {
        self.role == "admin" && self.can_enter()
    }
    fn public(&self) -> Value {
        json!({"handle":self.name,"role":self.role,"revoked":self.revoked,
            "status":if self.revoked {"revoked"} else {"active"},
            "has_password":self.password.is_some(),"has_token":self.has_token(),
            "created_at":self.created,"updated_at":self.updated})
    }
}

/// Handles differ by more than letter case. An exact match still comes first,
/// because an older server could store both spellings.
fn find(db: &Connection, handle: &str) -> Result<Option<Member>> {
    db.query_row(
        &format!(
            "SELECT {COLUMNS} FROM members WHERE name=?1 COLLATE NOCASE ORDER BY name<>?1,name LIMIT 1"
        ),
        [handle],
        Member::read,
    )
    .optional()
    .checked()
}
fn exact(db: &Connection, name: &str) -> Result<Option<Member>> {
    Ok(find(db, name)?.filter(|m| m.name == name))
}
fn all(db: &Connection) -> Result<Vec<Member>> {
    let mut stmt = db
        .prepare(&format!(
            "SELECT {COLUMNS} FROM members ORDER BY revoked,name COLLATE NOCASE,name"
        ))
        .checked()?;
    let rows = stmt.query_map([], Member::read).checked()?;
    rows.collect::<rusqlite::Result<_>>().checked()
}

pub(super) fn authenticate(db: &Connection, caller: &Caller, now: i64) -> Result<Principal> {
    let read = |r: &Row<'_>| {
        Ok(Principal {
            user: r.get(0)?,
            role: r.get(1)?,
        })
    };
    let (found, refused) = match &caller.credential {
        Credential::Token(token) => (
            db.query_row(
                "SELECT name,role FROM members WHERE digest=?1 AND revoked=0",
                [digest(token)],
                read,
            ),
            BAD_TOKEN,
        ),
        Credential::Session(token) => (
            db.query_row(
                "SELECT name,role FROM sessions JOIN members ON name=member
                 WHERE token_hash=?1 AND expires_at>?2 AND revoked=0",
                params![digest(token), now],
                read,
            ),
            SIGNED_OUT,
        ),
    };
    let who = found.optional().checked()?.ok_or(refused)?;
    if caller
        .expected
        .as_ref()
        .is_some_and(|name| *name != who.user)
    {
        return Err(refused.into());
    }
    Ok(who)
}
fn administrator(db: &Connection, caller: &Caller, now: i64) -> Result<Principal> {
    let who = authenticate(db, caller, now)?;
    if !may(&who.role, "members") {
        return Err(DENIED.into());
    }
    Ok(who)
}

fn open(db: &Connection, member: &str, via: &str, now: i64) -> Result<String> {
    let token = secret()?;
    db.execute("DELETE FROM sessions WHERE expires_at<=?1", [now])
        .checked()?;
    db.execute(
        "INSERT INTO sessions(token_hash,member,created_at,expires_at,via) VALUES(?1,?2,?3,?4,?5)",
        params![digest(&token), member, now, now + SESSION_SECONDS, via],
    )
    .checked()?;
    db.execute(
        "DELETE FROM sessions WHERE member=?1 AND rowid NOT IN
         (SELECT rowid FROM sessions WHERE member=?1 ORDER BY created_at DESC,rowid DESC LIMIT ?2)",
        params![member, SESSIONS],
    )
    .checked()?;
    Ok(token)
}
fn close(db: &Connection, member: &str) -> Result<()> {
    db.execute("DELETE FROM sessions WHERE member=?1", [member])
        .checked()?;
    Ok(())
}

/// Apply one change to one member, or refuse it as a whole.
fn apply(
    db: &Connection,
    now: i64,
    before: Option<Member>,
    name: String,
    target: Target,
    change: &Change,
) -> Result<Changed> {
    let was_admin = before.as_ref().is_some_and(Member::administers);
    let mut member = match before {
        // Adding someone back is a fresh start. The earlier password stays out.
        Some(old) if old.revoked && target != Target::Existing => Member {
            password: None,
            revoked: false,
            ..old
        },
        Some(_) if target == Target::New => return Err(EXISTS.into()),
        Some(old) => old,
        None if target == Target::Existing => return Err(NO_MEMBER.into()),
        None => Member {
            name,
            role: change.role.clone().ok_or("Choose a role.")?,
            digest: random::<{ DIGEST + 1 }>()?.to_vec(),
            password: None,
            revoked: false,
            created: Some(now),
            updated: None,
        },
    };
    member.updated = Some(now);
    member.revoked = change.revoked.unwrap_or(member.revoked);
    let credentials = change.password.is_some() || change.issue_token;
    if member.revoked && (credentials || change.role.is_some()) {
        return Err(REVOKED.into());
    }
    if let Some(role) = &change.role {
        if !ROLES.iter().any(|(name, _)| name == role) {
            return Err("Unknown team role.".into());
        }
        member.role.clone_from(role);
    }
    if let Some(hash) = &change.password {
        member.password = Some(hash.as_str().to_owned());
    }
    let mut token = None;
    if change.issue_token {
        let issued = secret()?;
        member.digest = digest(&issued);
        token = Some(issued);
    } else if member.revoked {
        // Older servers know nothing of the flag. Without its digest a token
        // stays refused there too.
        member.digest = random::<{ DIGEST + 1 }>()?.to_vec();
    }
    if !member.revoked && !member.can_enter() {
        return Err(NO_CREDENTIAL.into());
    }
    if was_admin
        && !member.administers()
        && !all(db)?
            .iter()
            .any(|m| m.name != member.name && m.administers())
    {
        return Err(LAST_ADMIN.into());
    }
    db.execute(
        "INSERT INTO members(name,role,digest,password_hash,revoked,created_at,updated_at)
         VALUES(?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(name) DO UPDATE SET role=excluded.role,
         digest=excluded.digest,password_hash=excluded.password_hash,revoked=excluded.revoked,
         updated_at=excluded.updated_at",
        params![
            member.name,
            member.role,
            member.digest,
            member.password,
            member.revoked,
            member.created,
            member.updated
        ],
    )
    .checked()?;
    if member.revoked || change.password.is_some() {
        close(db, &member.name)?;
    } else if token.is_some() {
        // The replaced token also ends the browsers that signed in with it.
        db.execute(
            "DELETE FROM sessions WHERE member=?1 AND via='token'",
            [&member.name],
        )
        .checked()?;
    }
    Ok(Changed {
        member: member.public(),
        token,
    })
}

fn normal(handle: &str) -> Result<String> {
    let handle = handle.trim();
    label(handle).map_err(|e| format!("Invalid handle. {e}"))?;
    Ok(handle.to_ascii_lowercase())
}

impl Store {
    /// Issue or replace a CLI token on the service host.
    pub fn grant(&self, name: &str, role: &str) -> Result<String> {
        label(name)?;
        let change = Change {
            role: Some(role.to_owned()),
            issue_token: true,
            ..Change::default()
        };
        let now = self.now()?;
        self.write(|tx| {
            let before = exact(tx, name)?;
            apply(tx, now, before, name.to_owned(), Target::Any, &change)
        })?
        .token
        .ok_or_else(|| "Cannot generate a token.".into())
    }
    pub fn revoke(&self, name: &str) -> Result<()> {
        label(name)?;
        let now = self.now()?;
        self.write(|tx| {
            let before = exact(tx, name)?;
            if before.as_ref().is_some_and(|m| m.revoked) {
                return Err("This member is already revoked.".into());
            }
            let change = Change {
                revoked: Some(true),
                ..Change::default()
            };
            apply(tx, now, before, name.to_owned(), Target::Existing, &change)
        })?;
        Ok(())
    }
    /// Without a caller, the change comes from the operator of the service host.
    pub fn change_member(
        &self,
        caller: Option<&Caller>,
        handle: &str,
        target: Target,
        change: &Change,
    ) -> Result<Changed> {
        let name = normal(handle)?;
        let now = self.now()?;
        let changed = self.write(|tx| {
            if let Some(caller) = caller {
                administrator(tx, caller, now)?;
            }
            let before = find(tx, handle.trim())?;
            apply(tx, now, before, name, target, change)
        })?;
        self.restart_log();
        Ok(changed)
    }
    /// Refuse early, before any slow work. The change itself checks again.
    pub fn check_administrator(&self, caller: &Caller) -> Result<()> {
        administrator(&self.db, caller, self.now()?).map(|_| ())
    }
    pub fn whoami(&self, caller: &Caller) -> Result<Principal> {
        authenticate(&self.db, caller, self.now()?)
    }
    pub fn members(&self) -> Result<Value> {
        Ok(json!(
            all(&self.db)?
                .iter()
                .map(Member::public)
                .collect::<Vec<_>>()
        ))
    }
    pub fn roster(&self, project: &str, caller: &Caller) -> Result<Value> {
        let now = self.now()?;
        let tx = self.db.unchecked_transaction().checked()?;
        let who = authenticate(&tx, caller, now)?;
        let members = self.members()?;
        tx.commit().checked()?;
        let roles = ROLES.map(|(role, can)| json!({"role":role,"can":can}));
        Ok(
            json!({"project":project,"user":who.user,"role":who.role,"members":members,"roles":roles}),
        )
    }

    /// Open a session for a handle and its password. None when they do not
    /// match, whatever the reason.
    pub fn sign_in(&self, handle: &str, text: &str) -> Result<Option<Opened>> {
        let handle = handle.trim();
        let known = if label(handle).is_ok() {
            find(&self.db, handle)?.filter(|m| !m.revoked)
        } else {
            None
        };
        let stored = known.as_ref().and_then(|m| m.password.as_deref());
        if !password::verify(text, stored)? {
            return Ok(None);
        }
        let Some(known) = known else { return Ok(None) };
        let now = self.now()?;
        let opened = self.write(|tx| {
            // The password may have changed while it was being checked.
            let Some(member) =
                exact(tx, &known.name)?.filter(|m| !m.revoked && m.password == known.password)
            else {
                return Ok(None);
            };
            Ok(Some(Opened {
                secret: open(tx, &member.name, "password", now)?,
                who: Principal {
                    user: member.name,
                    role: member.role,
                },
            }))
        })?;
        self.restart_log();
        Ok(opened)
    }
    /// Open a session for a CLI token, so that a browser need not keep it.
    pub fn exchange(&self, token: &str) -> Result<Opened> {
        let caller = Caller {
            credential: Credential::Token(token.to_owned()),
            expected: None,
        };
        let now = self.now()?;
        self.write(|tx| {
            let who = authenticate(tx, &caller, now)?;
            Ok(Opened {
                secret: open(tx, &who.user, "token", now)?,
                who,
            })
        })
    }
    pub fn sign_out(&self, session: &str) -> Result<()> {
        self.write(|tx| {
            tx.execute(
                "DELETE FROM sessions WHERE token_hash=?1",
                [digest(session)],
            )
            .checked()?;
            Ok(())
        })
    }
    /// Change the caller's own password and end all other sessions. A browser
    /// gets a new session in place of its old one.
    pub fn change_password(&self, caller: &Caller, old: &str, new: &str) -> Result<Option<Opened>> {
        password::check(new)?;
        let who = self.whoami(caller)?;
        let stored = exact(&self.db, &who.user)?
            .and_then(|m| m.password)
            .ok_or("You have no password yet. Ask an administrator to set one.")?;
        if !password::verify(old, Some(&stored))? {
            return Err(WRONG_PASSWORD.into());
        }
        if old == new {
            return Err("Choose a password that differs from the current one.".into());
        }
        let hash = password::hash(new)?;
        let now = self.now()?;
        let opened = self.write(|tx| {
            let who = authenticate(tx, caller, now)?;
            let before = exact(tx, &who.user)?;
            if before.as_ref().and_then(|m| m.password.as_ref()) != Some(&stored) {
                return Err(WRONG_PASSWORD.into());
            }
            let change = Change {
                password: Some(hash),
                ..Change::default()
            };
            apply(tx, now, before, who.user.clone(), Target::Existing, &change)?;
            Ok(match caller.credential {
                Credential::Token(_) => None,
                Credential::Session(_) => Some(Opened {
                    secret: open(tx, &who.user, "password", now)?,
                    who,
                }),
            })
        })?;
        self.restart_log();
        Ok(opened)
    }
}
