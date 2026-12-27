//! Run history in SQLite (`<data>/hoodedlay/runs.sqlite`), so it outlives
//! Client.txt, which players clear and the game never trims.
//!
//! Log imports upsert sessions and runs by their stable keys (session start;
//! session + area id + seed), so reading the same log again changes nothing.
//! Deleting only sets a `deleted` flag: a re-import can't bring a deleted row
//! back, and it can be undone.
//!
//! Only the watcher thread touches the connection.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use super::{AreaKind, Character, Currency, Location, Loot, Run, RunKey, Session};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS sessions (
    id          INTEGER PRIMARY KEY,  -- start time, unix seconds
    ended       INTEGER,
    last_seen   INTEGER NOT NULL,
    char_name   TEXT,
    char_class  TEXT,
    char_level  INTEGER,
    paused_secs INTEGER NOT NULL,
    afk_secs    INTEGER NOT NULL,
    loc_name    TEXT,
    loc_kind    TEXT,
    loc_area    TEXT,                 -- the run being played, if any
    loc_seed    INTEGER,
    loc_since   INTEGER,
    loc_afk     INTEGER,
    deleted     INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS runs (
    session_id    INTEGER NOT NULL,
    area_id       TEXT NOT NULL,
    seed          INTEGER NOT NULL,
    ord           INTEGER NOT NULL,
    name          TEXT NOT NULL,
    kind          TEXT NOT NULL,
    area_level    INTEGER NOT NULL,
    first_entered INTEGER NOT NULL,
    active_secs   INTEGER NOT NULL,
    visits        INTEGER NOT NULL,
    deaths        INTEGER NOT NULL,
    loot_amount   REAL,
    loot_currency TEXT,
    loot_note     TEXT,
    deleted       INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (session_id, area_id, seed)
);
CREATE TABLE IF NOT EXISTS settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
";

pub const SETTING_LOG_PATH: &str = "log_path";

pub fn db_path() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "hoodedlay").map(|d| d.data_dir().join("runs.sqlite"))
}

pub struct Db {
    conn: Connection,
}

impl Db {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let conn = Connection::open(path)?;
        // Append commits instead of creating and syncing a rollback journal
        // every second. Keep FULL durability for user-entered loot and edits.
        // A busy database can refuse the journal switch. Keep using its
        // existing mode in that case instead of falling back to memory.
        if let Err(e) = conn.pragma_update(None, "journal_mode", "WAL") {
            eprintln!("hoodedlay: couldn't enable SQLite WAL: {e}");
        }
        conn.pragma_update(None, "synchronous", "FULL")?;
        Self::init(conn)
    }

    #[cfg(test)]
    pub(super) fn open_rollback(path: &Path) -> rusqlite::Result<Self> {
        Self::init(Connection::open(path)?)
    }

    /// Fallback when the file can't be opened: works, but forgets on exit.
    pub fn in_memory() -> rusqlite::Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> rusqlite::Result<Self> {
        conn.execute_batch(SCHEMA)?;
        Ok(Self { conn })
    }

    /// Writes the sessions as the log shows them. Loot and deleted flags are
    /// left alone.
    pub fn upsert(&mut self, sessions: &[Session]) -> rusqlite::Result<()> {
        let tx = self.conn.transaction()?;
        for s in sessions {
            upsert_session(&tx, s)?;
        }
        tx.commit()
    }

    /// Ordinary log traffic only advances the live session's clock.
    pub fn touch(&self, session: &Session) -> rusqlite::Result<bool> {
        let mut stmt = self.conn.prepare_cached("UPDATE sessions SET last_seen = ?2 WHERE id = ?1")?;
        Ok(stmt.execute(params![session.id(), session.last_seen])? == 1)
    }

    /// Every session and run not deleted, oldest first, with loot filled in.
    pub fn load(&self) -> rusqlite::Result<Vec<Session>> {
        let mut runs: HashMap<i64, Vec<Run>> = HashMap::new();
        let mut stmt = self.conn.prepare(
            "SELECT session_id, area_id, seed, name, kind, area_level, first_entered, active_secs,
                    visits, deaths, loot_amount, loot_currency, loot_note
             FROM runs WHERE deleted = 0 ORDER BY session_id, ord",
        )?;
        let rows = stmt.query_map([], |r| {
            let loot = r.get::<_, Option<f64>>(10)?.map(|amount| Loot {
                amount,
                currency: Currency::from_short(&r.get::<_, Option<String>>(11).ok().flatten().unwrap_or_default()),
                note: r.get::<_, Option<String>>(12).ok().flatten().unwrap_or_default(),
            });
            Ok((
                r.get::<_, i64>(0)?,
                Run {
                    area_id: r.get(1)?,
                    seed: r.get::<_, i64>(2)? as u64,
                    name: r.get(3)?,
                    kind: AreaKind::from_label(&r.get::<_, String>(4)?),
                    area_level: r.get(5)?,
                    first_entered: r.get(6)?,
                    active_secs: r.get(7)?,
                    visits: r.get(8)?,
                    deaths: r.get(9)?,
                    loot,
                },
            ))
        })?;
        for row in rows {
            let (session, run) = row?;
            runs.entry(session).or_default().push(run);
        }

        let mut stmt = self.conn.prepare(
            "SELECT id, ended, last_seen, char_name, char_class, char_level, paused_secs, afk_secs,
                    loc_name, loc_kind, loc_area, loc_seed, loc_since, loc_afk
             FROM sessions WHERE deleted = 0 ORDER BY id",
        )?;
        let rows = stmt.query_map([], |r| {
            let id: i64 = r.get(0)?;
            let runs = runs.remove(&id).unwrap_or_default();
            let character = match (r.get::<_, Option<String>>(3)?, r.get::<_, Option<String>>(4)?) {
                (Some(name), Some(class)) => Some(Character {
                    name,
                    class,
                    level: r.get::<_, Option<u32>>(5)?.unwrap_or(0),
                }),
                _ => None,
            };
            let location = match (r.get::<_, Option<String>>(8)?, r.get::<_, Option<i64>>(12)?) {
                (Some(name), Some(since)) => {
                    let area: Option<String> = r.get(10)?;
                    let seed = r.get::<_, Option<i64>>(11)?.map(|s| s as u64);
                    Some(Location {
                        name,
                        kind: AreaKind::from_label(&r.get::<_, Option<String>>(9)?.unwrap_or_default()),
                        // Resolved against the runs left after deletions.
                        run: area.and_then(|a| runs.iter().position(|run| run.area_id == a && Some(run.seed) == seed)),
                        since,
                        afk: r.get::<_, Option<bool>>(13)?.unwrap_or(false),
                    })
                }
                _ => None,
            };
            Ok(Session {
                started: id,
                ended: r.get(1)?,
                last_seen: r.get(2)?,
                character,
                runs,
                paused_secs: r.get(6)?,
                afk_secs: r.get(7)?,
                location,
            })
        })?;
        rows.collect()
    }

    pub fn set_loot(&self, key: &RunKey, loot: Option<&Loot>) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE runs SET loot_amount = ?4, loot_currency = ?5, loot_note = ?6
             WHERE session_id = ?1 AND area_id = ?2 AND seed = ?3",
            params![
                key.session,
                key.area_id,
                key.seed as i64,
                loot.map(|l| l.amount),
                loot.map(|l| l.currency.short()),
                loot.map(|l| l.note.as_str()),
            ],
        )?;
        Ok(())
    }

    pub fn set_session_deleted(&self, session: i64, deleted: bool) -> rusqlite::Result<()> {
        self.conn
            .execute("UPDATE sessions SET deleted = ?2 WHERE id = ?1", params![session, deleted])?;
        Ok(())
    }

    pub fn set_run_deleted(&self, key: &RunKey, deleted: bool) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE runs SET deleted = ?4 WHERE session_id = ?1 AND area_id = ?2 AND seed = ?3",
            params![key.session, key.area_id, key.seed as i64, deleted],
        )?;
        Ok(())
    }

    pub fn setting(&self, key: &str) -> rusqlite::Result<Option<String>> {
        self.conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0))
            .optional()
    }

    /// `None` removes the setting.
    pub fn set_setting(&self, key: &str, value: Option<&str>) -> rusqlite::Result<()> {
        match value {
            Some(v) => self.conn.execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, v],
            )?,
            None => self.conn.execute("DELETE FROM settings WHERE key = ?1", [key])?,
        };
        Ok(())
    }
}

fn upsert_session(tx: &Transaction, s: &Session) -> rusqlite::Result<()> {
    let loc = s.location.as_ref();
    let loc_run = loc.and_then(|l| l.run).and_then(|i| s.runs.get(i));
    tx.execute(
        "INSERT INTO sessions (id, ended, last_seen, char_name, char_class, char_level, paused_secs,
                               afk_secs, loc_name, loc_kind, loc_area, loc_seed, loc_since, loc_afk)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
         ON CONFLICT(id) DO UPDATE SET
            ended = excluded.ended, last_seen = excluded.last_seen,
            char_name = excluded.char_name, char_class = excluded.char_class,
            char_level = excluded.char_level, paused_secs = excluded.paused_secs,
            afk_secs = excluded.afk_secs, loc_name = excluded.loc_name,
            loc_kind = excluded.loc_kind, loc_area = excluded.loc_area,
            loc_seed = excluded.loc_seed, loc_since = excluded.loc_since,
            loc_afk = excluded.loc_afk",
        params![
            s.started,
            s.ended,
            s.last_seen,
            s.character.as_ref().map(|c| &c.name),
            s.character.as_ref().map(|c| &c.class),
            s.character.as_ref().map(|c| c.level),
            s.paused_secs,
            s.afk_secs,
            loc.map(|l| &l.name),
            loc.map(|l| l.kind.label()),
            loc_run.map(|r| &r.area_id),
            loc_run.map(|r| r.seed as i64),
            loc.map(|l| l.since),
            loc.map(|l| l.afk),
        ],
    )?;
    let mut stmt = tx.prepare_cached(
        "INSERT INTO runs (session_id, area_id, seed, ord, name, kind, area_level, first_entered,
                           active_secs, visits, deaths)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
         ON CONFLICT(session_id, area_id, seed) DO UPDATE SET
            ord = excluded.ord, name = excluded.name, kind = excluded.kind,
            area_level = excluded.area_level, first_entered = excluded.first_entered,
            active_secs = excluded.active_secs, visits = excluded.visits, deaths = excluded.deaths",
    )?;
    for (i, r) in s.runs.iter().enumerate() {
        stmt.execute(params![
            s.started,
            r.area_id,
            r.seed as i64,
            i as i64,
            r.name,
            r.kind.label(),
            r.area_level,
            r.first_entered,
            r.active_secs,
            r.visits,
            r.deaths,
        ])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client_log::{Event, LogLine};
    use crate::runs::Tracker;

    fn tracker() -> Tracker {
        let mut t = Tracker::default();
        let area = |id: &str, seed| Event::AreaGenerated { level: 70, area_id: id.into(), seed };
        for (ts, e) in [
            (0, area("HideoutMaze", 1)),
            (10, area("MapA", 11)),
            (40, Event::LevelUp { name: "Me".into(), class: "Titan".into(), level: 80 }),
            (100, area("HideoutMaze", 1)),
            (130, area("MapB", u64::MAX)),
        ] {
            t.feed(LogLine { ts, event: e });
        }
        t
    }

    #[test]
    fn reopens_existing_history_and_persists_heartbeat() {
        let path = std::env::temp_dir().join(format!("hoodedlay-db-{}.sqlite", std::process::id()));
        let mut t = tracker();
        Db::open_rollback(&path).unwrap().upsert(&t.sessions).unwrap();
        {
            let db = Db::open(&path).unwrap();
            assert_eq!(db.load().unwrap(), t.sessions);
            t.sessions[0].last_seen += 5;
            assert!(db.touch(&t.sessions[0]).unwrap());
        }
        assert_eq!(Db::open(&path).unwrap().load().unwrap(), t.sessions);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn round_trips_a_live_session() {
        let mut db = Db::in_memory().unwrap();
        let t = tracker();
        db.upsert(&t.sessions).unwrap();
        assert_eq!(db.load().unwrap(), t.sessions);
        // Importing again is a no-op.
        db.upsert(&t.sessions).unwrap();
        assert_eq!(db.load().unwrap(), t.sessions);
    }

    #[test]
    fn loot_and_deletes_survive_reimport() {
        let mut db = Db::in_memory().unwrap();
        let t = tracker();
        db.upsert(&t.sessions).unwrap();
        let s = &t.sessions[0];
        let a = s.run_key(&s.runs[0]);
        let b = s.run_key(&s.runs[1]);
        let loot = Loot { amount: 2.5, currency: Currency::Divine, note: "ring".into() };
        db.set_loot(&a, Some(&loot)).unwrap();
        db.set_run_deleted(&b, true).unwrap();
        db.upsert(&t.sessions).unwrap();

        let loaded = db.load().unwrap();
        assert_eq!(loaded[0].runs.len(), 1);
        assert_eq!(loaded[0].runs[0].loot.as_ref(), Some(&loot));
        // Standing in the deleted run: no run, and its time counts nowhere.
        assert_eq!(loaded[0].location.as_ref().unwrap().run, None);
        assert_eq!(loaded[0].active_secs(200), 90);
        assert_eq!(loaded[0].paused_secs(200), 40);

        db.set_run_deleted(&b, false).unwrap();
        assert_eq!(db.load().unwrap()[0].runs.len(), 2);
        db.set_session_deleted(s.id(), true).unwrap();
        db.upsert(&t.sessions).unwrap();
        assert!(db.load().unwrap().is_empty());
    }

    #[test]
    fn settings() {
        let db = Db::in_memory().unwrap();
        assert_eq!(db.setting(SETTING_LOG_PATH).unwrap(), None);
        db.set_setting(SETTING_LOG_PATH, Some("/x/Client.txt")).unwrap();
        db.set_setting(SETTING_LOG_PATH, Some("/y/Client.txt")).unwrap();
        assert_eq!(db.setting(SETTING_LOG_PATH).unwrap().as_deref(), Some("/y/Client.txt"));
        db.set_setting(SETTING_LOG_PATH, None).unwrap();
        assert_eq!(db.setting(SETTING_LOG_PATH).unwrap(), None);
    }
}
