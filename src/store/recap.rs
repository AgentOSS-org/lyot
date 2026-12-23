//! Totals for one person's own terminal. Reads counters only, never a source
//! name, so the result is safe to print on something meant for sharing.
use super::{Checked, Result, Store};

const DAY: i64 = 86_400;

/// Calls and tokens over one period.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub calls: i64,
    pub input: i64,
    pub output: i64,
}

/// Lifetime counters outlive history. The two windows are whole UTC days.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Recap {
    pub today: Tally,
    pub week: Tally,
    pub all: Tally,
}

impl Store {
    pub fn recap(&self) -> Result<Recap> {
        let tx = self.db.unchecked_transaction().checked()?;
        let read = |sql: &str, since: i64| {
            tx.query_row(sql, [since], |r| {
                Ok(Tally {
                    calls: r.get(0)?,
                    input: r.get(1)?,
                    output: r.get(2)?,
                })
            })
            .checked()
        };
        let days = "SELECT coalesce(sum(calls),0),coalesce(sum(input),0),coalesce(sum(output),0)
             FROM usage_days WHERE day>=?1";
        let today = self.now()? / DAY * DAY;
        let recap = Recap {
            today: read(days, today)?,
            week: read(days, today - 6 * DAY)?,
            all: read(
                "SELECT coalesce(sum(calls),0),coalesce(sum(input),0),coalesce(sum(output),0)
                 FROM usage_local WHERE ?1=0",
                0,
            )?,
        };
        tx.commit().checked()?;
        Ok(recap)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Profile, render};

    #[test]
    fn windows_are_utc_days_and_outlive_history() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Store::open_at(&dir.path().join("state"), "recap").unwrap();
        assert_eq!(db.recap().unwrap(), Recap::default());
        let input = r#"[{"id":1,"status":"ok"}]"#;
        let output = render(input, &Profile::default()).unwrap();
        for source in ["one", "two"] {
            db.record(source, input, &output, &Profile::default(), None)
                .unwrap();
        }
        // Rows carry their own recorded day, so move them instead of waiting.
        let today = db.now().unwrap() / DAY * DAY;
        let shift = |source: &str, days: i64| {
            db.db
                .execute(
                    "UPDATE usage_days SET day=?2 WHERE source=?1",
                    rusqlite::params![source, today - days * DAY],
                )
                .unwrap();
        };
        shift("one", 0);
        shift("two", 6);
        let calls = |r: Recap| [r.today.calls, r.week.calls, r.all.calls];
        let recap = db.recap().unwrap();
        assert_eq!(calls(recap), [1, 2, 2]);
        assert_eq!(recap.all.input, 2 * recap.today.input);
        shift("two", 7);
        assert_eq!(calls(db.recap().unwrap()), [1, 1, 2]);
        db.clear().unwrap();
        assert_eq!(calls(db.recap().unwrap()), [1, 1, 2]);
        db.clock = Some(today + DAY);
        assert_eq!(calls(db.recap().unwrap()), [0, 1, 2]);
    }
}
