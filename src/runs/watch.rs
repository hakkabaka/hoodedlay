//! The runs worker: one background thread that tails `Client.txt`, imports
//! what it finds into the run database, applies the UI's edits, and
//! publishes the result.
//!
//! The log is only ever opened for reading. It's polled once a second, so no
//! file-notification crate is needed and it behaves the same on every OS.

use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::db::{self, Db, SETTING_LOG_PATH};
use super::{Loot, RunKey, Session, Tracker};
use crate::client_log::{Event, LineParser};

const POLL: Duration = Duration::from_secs(1);
const RETRY: Duration = Duration::from_secs(5);
/// Override for the log location.
pub const ENV_LOG_PATH: &str = "HOODEDLAY_CLIENT_LOG";

#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    /// No path set and none of the usual install locations has a log.
    NotFound,
    Loading,
    Watching,
    Error(String),
}

#[derive(Debug, Clone)]
pub struct Snapshot {
    pub path: Option<PathBuf>,
    pub status: Status,
    /// From the database: everything not deleted, oldest first.
    pub sessions: Arc<Vec<Session>>,
    /// Changes on history reloads, but not when only last_seen advances.
    pub history_revision: u64,
    /// Set if history can't be saved or loaded.
    pub db_error: Option<String>,
}

/// Edits from the UI. `bool` is "deleted": `false` undoes a delete.
#[derive(Debug, Clone)]
pub enum Command {
    /// `None` goes back to auto-detecting.
    SetPath(Option<PathBuf>),
    SetLoot(RunKey, Option<Loot>),
    DeleteSession(i64, bool),
    DeleteRun(RunKey, bool),
}

pub struct RunsWorker {
    snapshot: Arc<Mutex<Snapshot>>,
    tx: Sender<Command>,
}

impl RunsWorker {
    pub fn spawn(on_change: impl Fn() + Send + 'static) -> Self {
        let snapshot = Arc::new(Mutex::new(Snapshot {
            path: None,
            status: Status::Loading,
            sessions: Arc::new(Vec::new()),
            history_revision: 0,
            db_error: None,
        }));
        let (tx, rx) = mpsc::channel();
        let shared = snapshot.clone();
        std::thread::spawn(move || run(&rx, &shared, &on_change));
        Self { snapshot, tx }
    }

    pub fn snapshot(&self) -> Snapshot {
        self.snapshot.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub fn send(&self, cmd: Command) {
        let _ = self.tx.send(cmd);
    }
}

fn open_db() -> (Db, Option<String>) {
    let fallback = |msg: String| {
        let db = Db::in_memory().expect("in-memory SQLite");
        (db, Some(format!("{msg}; history won't be kept after you quit")))
    };
    match db::db_path() {
        Some(p) => match Db::open(&p) {
            Ok(db) => (db, None),
            Err(e) => fallback(format!("couldn't open {}: {e}", p.display())),
        },
        None => fallback("no data directory".into()),
    }
}

fn run(rx: &Receiver<Command>, shared: &Mutex<Snapshot>, on_change: &dyn Fn()) {
    let (mut db, mut db_error) = open_db();
    let mut choice = db.setting(SETTING_LOG_PATH).ok().flatten().map(PathBuf::from);
    let mut reader: Option<(PathBuf, Reader)> = None;
    let mut status = Status::Loading;
    // History shows right away, before the log is read.
    let mut changed = true;

    loop {
        let path = choice.clone().or_else(detect_log_path);
        if reader.as_ref().map(|(p, _)| p) != path.as_ref() {
            reader = path.map(|p| (p, Reader::default()));
            changed = true;
        }
        let (new_status, wait) = match &mut reader {
            None => (Status::NotFound, RETRY),
            Some((path, r)) => {
                let before = r.tracker.sessions.len();
                let last_seen = r.tracker.sessions.last().map(|s| s.last_seen);
                match r.read_new(path) {
                    Ok(Batch::Heartbeat) if !r.first_pass && !changed && db_error.is_none() => {
                        if let Some(s) = r.tracker.sessions.last()
                            && last_seen != Some(s.last_seen)
                        {
                            match publish_heartbeat(&mut db, shared, s) {
                                Ok(true) => on_change(),
                                Ok(false) => {}
                                Err(e) => {
                                    db_error = Some(format!("couldn't save runs: {e}"));
                                    changed = true;
                                }
                            }
                        }
                        (Status::Watching, POLL)
                    }
                    Ok(fed) => {
                        if fed != Batch::Idle || r.first_pass {
                            // Only the last session can change, plus any
                            // that started in this batch.
                            let from = if r.first_pass { 0 } else { before.saturating_sub(1) };
                            r.first_pass = false;
                            let from = from.min(r.tracker.sessions.len());
                            if let Err(e) = db.upsert(&r.tracker.sessions[from..]) {
                                db_error = Some(format!("couldn't save runs: {e}"));
                            }
                            changed = true;
                        }
                        (Status::Watching, POLL)
                    }
                    Err(e) => {
                        *r = Reader::default();
                        (Status::Error(e.to_string()), RETRY)
                    }
                }
            }
        };
        if new_status != status {
            status = new_status;
            changed = true;
        }

        if std::mem::take(&mut changed) {
            let sessions = match db.load() {
                Ok(s) => Arc::new(s),
                Err(e) => {
                    db_error = Some(format!("couldn't load runs: {e}"));
                    Arc::new(Vec::new())
                }
            };
            {
                let mut snap = shared.lock().unwrap_or_else(|p| p.into_inner());
                snap.path = reader.as_ref().map(|(p, _)| p.clone());
                snap.status = status.clone();
                snap.sessions = sessions;
                snap.history_revision += 1;
                snap.db_error = db_error.clone();
            }
            on_change();
        }

        match rx.recv_timeout(wait) {
            Ok(cmd) => {
                let result = match cmd {
                    Command::SetPath(p) => {
                        let r = db.set_setting(
                            SETTING_LOG_PATH,
                            p.as_ref().map(|p| p.to_string_lossy()).as_deref(),
                        );
                        choice = p;
                        r
                    }
                    Command::SetLoot(key, loot) => db.set_loot(&key, loot.as_ref()),
                    Command::DeleteSession(id, deleted) => db.set_session_deleted(id, deleted),
                    Command::DeleteRun(key, deleted) => db.set_run_deleted(&key, deleted),
                };
                if let Err(e) = result {
                    db_error = Some(format!("couldn't save: {e}"));
                }
                changed = true;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Keep loot and tombstones from the published snapshot. The worker is the
/// only writer. If a frame still holds the old snapshot, copy outside the lock.
fn publish_heartbeat(db: &mut Db, shared: &Mutex<Snapshot>, s: &Session) -> rusqlite::Result<bool> {
    if !db.touch(s)? {
        db.upsert(std::slice::from_ref(s))?;
        let sessions = Arc::new(db.load()?);
        let mut snap = shared.lock().unwrap_or_else(|p| p.into_inner());
        snap.sessions = sessions;
        snap.history_revision += 1;
        return Ok(true);
    }
    let mut snap = shared.lock().unwrap_or_else(|p| p.into_inner());
    let Ok(i) = snap.sessions.binary_search_by_key(&s.id(), Session::id) else {
        return Ok(false); // deleted session
    };
    if let Some(sessions) = Arc::get_mut(&mut snap.sessions) {
        sessions[i].last_seen = s.last_seen;
    } else {
        let old = snap.sessions.clone();
        drop(snap);
        let mut sessions = (*old).clone();
        sessions[i].last_seen = s.last_seen;
        shared.lock().unwrap_or_else(|p| p.into_inner()).sessions = Arc::new(sessions);
    }
    Ok(true)
}

#[derive(Debug, PartialEq, Eq)]
enum Batch {
    Idle,
    /// Only Event::Other lines. Tracker updates last_seen but no run data.
    Heartbeat,
    Events,
}

struct Reader {
    tracker: Tracker,
    parser: LineParser,
    offset: u64,
    /// A line the game hasn't finished writing yet.
    partial: Vec<u8>,
    first_pass: bool,
}

impl Default for Reader {
    fn default() -> Self {
        Self {
            tracker: Tracker::default(),
            parser: LineParser::default(),
            offset: 0,
            partial: Vec::new(),
            first_pass: true,
        }
    }
}

impl Reader {
    /// Reads whatever was appended since last time.
    fn read_new(&mut self, path: &Path) -> std::io::Result<Batch> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        if len < self.offset {
            // Truncated or replaced: start over.
            *self = Self::default();
        }
        if len == self.offset {
            return Ok(Batch::Idle);
        }
        let mut reader = BufReader::with_capacity(1 << 16, file);
        reader.seek(SeekFrom::Start(self.offset))?;
        let mut fed = Batch::Idle;
        loop {
            let n = reader.read_until(b'\n', &mut self.partial)?;
            if n == 0 {
                break;
            }
            self.offset += n as u64;
            if self.partial.last() != Some(&b'\n') {
                break;
            }
            let line = String::from_utf8_lossy(&self.partial);
            if let Some(l) = self.parser.parse(&line) {
                if l.event != Event::Other {
                    fed = Batch::Events;
                } else if fed == Batch::Idle {
                    fed = Batch::Heartbeat;
                }
                self.tracker.feed(l);
            }
            self.partial.clear();
        }
        Ok(fed)
    }
}

/// The first existing `Client.txt` among the usual install locations, or
/// the `HOODEDLAY_CLIENT_LOG` override.
pub fn detect_log_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os(ENV_LOG_PATH).filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    candidates().into_iter().find(|p| p.is_file())
}

fn log_in(root: PathBuf) -> PathBuf {
    root.join("logs").join("Client.txt")
}

fn steam_game(steam_root: PathBuf) -> PathBuf {
    log_in(steam_root.join("steamapps").join("common").join("Path of Exile 2"))
}

#[cfg(windows)]
fn candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for var in ["ProgramFiles(x86)", "ProgramFiles"] {
        if let Some(pf) = std::env::var_os(var).map(PathBuf::from) {
            out.push(steam_game(pf.join("Steam")));
            out.push(log_in(pf.join("Grinding Gear Games").join("Path of Exile 2")));
        }
    }
    out
}

#[cfg(target_os = "linux")]
fn candidates() -> Vec<PathBuf> {
    let Some(base) = directories::BaseDirs::new() else {
        return Vec::new();
    };
    let home = base.home_dir();
    vec![
        // $XDG_DATA_HOME/Steam, usually ~/.local/share/Steam
        steam_game(base.data_dir().join("Steam")),
        steam_game(home.join(".steam").join("steam")),
        // Flatpak Steam
        steam_game(
            home.join(".var")
                .join("app")
                .join("com.valvesoftware.Steam")
                .join("data")
                .join("Steam"),
        ),
    ]
}

#[cfg(not(any(windows, target_os = "linux")))]
fn candidates() -> Vec<PathBuf> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn tails_appends_and_partial_lines() {
        let dir = std::env::temp_dir().join(format!("hoodedlay-tail-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Client.txt");
        let mut f = File::create(&path).unwrap();
        writeln!(f, "2026/12/19 23:06:19 1 [DEBUG Client 1] Generating level 72 area \"MapEpitaph\" with seed 5").unwrap();
        write!(f, "2026/12/19 23:06:20 1 [INFO Client 1] [SCENE] Set Source [Epi").unwrap();
        f.flush().unwrap();

        let mut r = Reader { parser: LineParser::utc(), ..Reader::default() };
        assert_eq!(r.read_new(&path).unwrap(), Batch::Events);
        assert_eq!(r.tracker.sessions[0].runs[0].name, "MapEpitaph");

        writeln!(f, "taph]").unwrap();
        f.flush().unwrap();
        assert_eq!(r.read_new(&path).unwrap(), Batch::Events);
        assert_eq!(r.tracker.sessions[0].runs[0].name, "Epitaph");
        assert_eq!(r.read_new(&path).unwrap(), Batch::Idle);

        writeln!(f, "2026/12/19 23:06:21 1 [INFO Client 1] unrelated").unwrap();
        assert_eq!(r.read_new(&path).unwrap(), Batch::Heartbeat);
        writeln!(f, "2026/12/19 23:06:22 1 [INFO Client 1] : AFK mode is now ON").unwrap();
        writeln!(f, "2026/12/19 23:06:23 1 [INFO Client 1] unrelated").unwrap();
        assert_eq!(r.read_new(&path).unwrap(), Batch::Events);

        // Truncation starts over.
        File::create(&path).unwrap();
        assert_eq!(r.read_new(&path).unwrap(), Batch::Idle);
        assert!(r.tracker.sessions.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn history(mut db: Db, count: i64) -> (Db, Session) {
        use crate::client_log::LogLine;
        let mut tracker = Tracker::default();
        for n in 0..count {
            let start = n * 10_000;
            tracker.feed(LogLine { ts: start, event: Event::LoginConnect });
            for seed in 0..20 {
                tracker.feed(LogLine {
                    ts: start + seed * 300,
                    event: Event::AreaGenerated {
                        level: 75,
                        area_id: "MapEpitaph".into(),
                        seed: seed as u64,
                    },
                });
            }
        }
        db.upsert(&tracker.sessions).unwrap();
        (db, tracker.sessions.pop().unwrap())
    }

    fn published(db: &Db) -> Mutex<Snapshot> {
        Mutex::new(Snapshot {
            path: None,
            status: Status::Watching,
            sessions: Arc::new(db.load().unwrap()),
            history_revision: 0,
            db_error: None,
        })
    }

    #[test]
    fn heartbeat_preserves_edits_and_outstanding_snapshots() {
        let (mut db, mut s) = history(Db::in_memory().unwrap(), 2);
        db.set_run_deleted(&s.run_key(&s.runs[1]), true).unwrap();
        db.set_loot(&s.run_key(&s.runs[0]), Some(&Loot::default())).unwrap();
        let shared = published(&db);
        let old = shared.lock().unwrap().sessions.clone();
        for _ in 0..2 {
            s.last_seen += 1;
            assert!(publish_heartbeat(&mut db, &shared, &s).unwrap());
            assert_eq!(*shared.lock().unwrap().sessions, db.load().unwrap());
        }
        assert_eq!(old[1].last_seen, s.last_seen - 2);
        assert_eq!(shared.lock().unwrap().history_revision, 0);

        db.set_session_deleted(s.id(), true).unwrap();
        let shared = published(&db);
        s.last_seen += 1;
        assert!(!publish_heartbeat(&mut db, &shared, &s).unwrap());
        assert_eq!(*shared.lock().unwrap().sessions, db.load().unwrap());
        db.set_session_deleted(s.id(), false).unwrap();
        assert_eq!(db.load().unwrap()[1].last_seen, s.last_seen);
    }

    /// Compare identical histories with and without filesystem commit costs.
    /// cargo test benchmark_heartbeat -- --ignored --nocapture
    #[test]
    #[ignore]
    fn benchmark_heartbeat() {
        use std::time::Instant;
        let dir = PathBuf::from("target").join(format!("heartbeat-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (disk, count) in [(false, 100), (true, 100), (true, 500)] {
            for incremental in [false, true] {
                let path = dir.join("history.sqlite");
                let db = match (disk, incremental) {
                    (false, _) => Db::in_memory(),
                    (true, false) => Db::open_rollback(&path),
                    (true, true) => Db::open(&path),
                }.unwrap();
                let (mut db, mut s) = history(db, count);
                let shared = published(&db);
                let start = Instant::now();
                for _ in 0..100 {
                    s.last_seen += 1;
                    if incremental {
                        assert!(publish_heartbeat(&mut db, &shared, &s).unwrap());
                    } else {
                        db.upsert(std::slice::from_ref(&s)).unwrap();
                        let sessions = Arc::new(db.load().unwrap());
                        shared.lock().unwrap().sessions = sessions;
                    }
                }
                println!("100 heartbeats, {} runs, disk={disk}, incremental={incremental}: {:?}", count * 20, start.elapsed());
                assert_eq!(*shared.lock().unwrap().sessions, db.load().unwrap());
                drop(db);
                if disk {
                    std::fs::remove_file(path).unwrap();
                }
            }
        }
        std::fs::remove_dir(dir).unwrap();
    }

    /// Parses the real log on this machine, if there is one.
    /// `cargo test real_log -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_log() {
        let path = detect_log_path().expect("no Client.txt found");
        let mut r = Reader::default();
        r.read_new(&path).unwrap();
        let now = chrono::Utc::now().timestamp();
        for s in &r.tracker.sessions {
            println!(
                "session {} char {:?} runs {} active {}s paused {}s",
                s.started,
                s.character.as_ref().map(|c| &c.name),
                s.runs.len(),
                s.active_secs(now),
                s.paused_secs(now)
            );
            for run in &s.runs {
                println!("  {:<24} {:<8} {:>5}s visits {} deaths {}", run.name, run.kind.label(), run.active_secs, run.visits, run.deaths);
            }
        }
    }
}
