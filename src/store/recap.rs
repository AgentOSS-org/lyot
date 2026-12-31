//! Totals for one person's own terminal and shareable proof cards. Reads
//! counters and non-sensitive format names only, never a source name or value.
use super::{Checked, Result, Store};
use serde::Serialize;

const DAY: i64 = 86_400;

/// Calls and tokens over one period.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Tally {
    pub calls: i64,
    pub input: i64,
    pub output: i64,
    pub recovered_tokens: i64,
    pub recovery_reads: i64,
}

impl Tally {
    pub const fn net(self) -> i64 {
        self.saved().saturating_sub(self.recovered_tokens)
    }
    pub const fn delivered(self) -> i64 {
        self.output.saturating_add(self.recovered_tokens)
    }

    pub const fn saved(self) -> i64 {
        self.input.saturating_sub(self.output)
    }
}

/// Lifetime calls and tokens broken down by structured input format.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FormatTally {
    pub format: String,
    pub calls: i64,
    pub input: i64,
    pub output: i64,
}

impl FormatTally {
    pub const fn tally(&self) -> Tally {
        Tally {
            calls: self.calls,
            input: self.input,
            output: self.output,
            recovered_tokens: 0,
            recovery_reads: 0,
        }
    }
}

/// Lifetime counters outlive history. The two windows are whole UTC days.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Recap {
    pub today: Tally,
    pub week: Tally,
    pub all: Tally,
    pub formats: Vec<FormatTally>,
}

impl Store {
    /// Recovery reads affect the day of retrieval. Retain no IDs, pointers or values.
    pub fn record_recovery(&self, source: &str, tokens: usize) -> Result<()> {
        let day = self.now()? / DAY * DAY;
        let tokens = i64::try_from(tokens).map_err(|_| "Invalid recovery size.")?;
        self.write(|tx| {
            tx.execute(
                "INSERT INTO usage_recovery VALUES(?1,?2,1,?3)
                 ON CONFLICT(source,day) DO UPDATE SET reads=reads+1,tokens=tokens+excluded.tokens",
                rusqlite::params![source, day, tokens],
            )
            .checked()?;
            Ok(())
        })
    }

    /// Keep days with only follow-up reads, even after a reset or history expiry.
    pub fn daily(&self, days: u32) -> Result<Vec<(i64, Tally)>> {
        if !(1..=90).contains(&days) {
            return Err("Choose 1 to 90 days.".into());
        }
        let today = self.now()? / DAY * DAY;
        let mut stmt = self.db.prepare(
            "WITH RECURSIVE dates(day) AS (VALUES(?1) UNION ALL SELECT day+86400 FROM dates WHERE day<?2),
             first_view AS (SELECT day,sum(calls) c,sum(input) i,sum(output) o FROM usage_days WHERE day>=?1 GROUP BY day),
             recovery AS (SELECT day,sum(tokens) t,sum(reads) r FROM usage_recovery WHERE day>=?1 GROUP BY day)
             SELECT day,ifnull(c,0),ifnull(i,0),ifnull(o,0),ifnull(t,0),ifnull(r,0)
             FROM dates LEFT JOIN first_view USING(day) LEFT JOIN recovery USING(day) ORDER BY day"
        ).checked()?;
        stmt.query_map([today - i64::from(days - 1) * DAY, today], |r| {
            Ok((r.get(0)?, counts(r)?))
        })
        .checked()?
        .collect::<rusqlite::Result<_>>()
        .checked()
    }

    pub fn by_source(&self) -> Result<Vec<(String, Tally)>> {
        let mut stmt = self.db.prepare(
            "WITH recovery AS (SELECT source,sum(tokens) t,sum(reads) r FROM usage_recovery GROUP BY source)
             SELECT source,ifnull(calls,0),ifnull(input,0),ifnull(output,0),ifnull(t,0),ifnull(r,0)
             FROM usage_local FULL JOIN recovery USING(source) ORDER BY calls DESC,source"
        ).checked()?;
        stmt.query_map([], |r| Ok((r.get(0)?, counts(r)?)))
            .checked()?
            .collect::<rusqlite::Result<_>>()
            .checked()
    }

    pub fn recap(&self) -> Result<Recap> {
        let tx = self.db.unchecked_transaction().checked()?;
        let read = |sql: &str, since: i64| {
            let (tokens, reads) = tx.query_row(
                "SELECT coalesce(sum(tokens),0),coalesce(sum(reads),0) FROM usage_recovery WHERE day>=?1",
                [since],|r| Ok((r.get(0)?,r.get(1)?))).checked()?;
            tx.query_row(sql, [since], |r| {
                Ok(Tally {
                    calls: r.get(0)?,
                    input: r.get(1)?,
                    output: r.get(2)?,
                    recovered_tokens: tokens,
                    recovery_reads: reads,
                })
            })
            .checked()
        };
        let days = "SELECT coalesce(sum(calls),0),coalesce(sum(input),0),coalesce(sum(output),0)
             FROM usage_days WHERE day>=?1";
        let today = self.now()? / DAY * DAY;
        let mut stmt = tx
            .prepare(
                "SELECT format,calls,input,output FROM usage_formats
                 ORDER BY (input-output) DESC, calls DESC, format ASC",
            )
            .checked()?;
        let formats = stmt
            .query_map([], |r| {
                Ok(FormatTally {
                    format: r.get(0)?,
                    calls: r.get(1)?,
                    input: r.get(2)?,
                    output: r.get(3)?,
                })
            })
            .checked()?
            .collect::<rusqlite::Result<Vec<_>>>()
            .checked()?;
        drop(stmt);
        let recap = Recap {
            today: read(days, today)?,
            week: read(days, today - 6 * DAY)?,
            all: read(
                "SELECT coalesce(sum(calls),0),coalesce(sum(input),0),coalesce(sum(output),0)
                 FROM usage_local WHERE ?1=0",
                0,
            )?,
            formats,
        };
        tx.commit().checked()?;
        Ok(recap)
    }
}

fn counts(r: &rusqlite::Row<'_>) -> rusqlite::Result<Tally> {
    Ok(Tally {
        calls: r.get(1)?,
        input: r.get(2)?,
        output: r.get(3)?,
        recovered_tokens: r.get(4)?,
        recovery_reads: r.get(5)?,
    })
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
        let calls = |r: &Recap| [r.today.calls, r.week.calls, r.all.calls];
        let recap = db.recap().unwrap();
        assert_eq!(calls(&recap), [1, 2, 2]);
        assert_eq!(recap.all.input, 2 * recap.today.input);
        assert_eq!(recap.formats.len(), 1);
        assert_eq!(recap.formats[0].format, "JSON");
        assert_eq!(recap.formats[0].calls, 2);
        shift("two", 7);
        assert_eq!(calls(&db.recap().unwrap()), [1, 1, 2]);
        db.clear().unwrap();
        assert_eq!(calls(&db.recap().unwrap()), [1, 1, 2]);
        db.clock = Some(today + DAY);
        assert_eq!(calls(&db.recap().unwrap()), [0, 1, 2]);
    }
}
