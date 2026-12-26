//! Sessions and runs, built from `Client.txt` events. No UI code.
//!
//! - A **session** starts when a character enters its first area after a
//!   login (or after the log opens), and ends on the next login, game
//!   close or log reopening.
//! - A **run** is one area instance (area id + seed) in a session: a map, a
//!   campaign zone, or anything else that isn't a hideout or town. Coming
//!   back into the same instance (portal, respawn) adds to the same run.
//! - A run's time is the time from entering it to entering the next area,
//!   summed over every visit. Hideouts, towns and AFK pause the clock.

pub mod db;
pub mod watch;

use crate::client_log::{Event, LogLine};

/// After this long without any log line, an unclosed session is treated as
/// over (the game crashed or was killed). Any new line reopens the clock.
pub const STALE_SECS: i64 = 20 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Currency {
    #[default]
    Exalted,
    Divine,
    Chaos,
}

impl Currency {
    pub const ALL: [Currency; 3] = [Currency::Exalted, Currency::Divine, Currency::Chaos];

    pub fn short(self) -> &'static str {
        match self {
            Currency::Exalted => "ex",
            Currency::Divine => "div",
            Currency::Chaos => "chaos",
        }
    }

    pub fn from_short(s: &str) -> Self {
        Self::ALL.into_iter().find(|c| c.short() == s).unwrap_or_default()
    }
}

/// The user's estimate of what a run dropped.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Loot {
    pub amount: f64,
    pub currency: Currency,
    pub note: String,
}

impl Loot {
    pub fn is_empty(&self) -> bool {
        self.amount == 0.0 && self.note.trim().is_empty()
    }
}

/// Identifies a run across restarts: sessions are rebuilt from the same log
/// lines, so the session start and the area instance stay the same.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RunKey {
    pub session: i64,
    pub area_id: String,
    pub seed: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AreaKind {
    Map,
    Campaign,
    Town,
    Hideout,
    Other,
}

impl AreaKind {
    pub fn classify(area_id: &str) -> Self {
        let lower = area_id.to_ascii_lowercase();
        if lower.starts_with("hideout") {
            AreaKind::Hideout
        } else if lower.contains("town") {
            AreaKind::Town
        } else if lower.starts_with("map") {
            AreaKind::Map
        } else if is_campaign(area_id) {
            AreaKind::Campaign
        } else {
            AreaKind::Other
        }
    }

    /// Time here doesn't count toward any run.
    pub fn pauses(self) -> bool {
        matches!(self, AreaKind::Town | AreaKind::Hideout)
    }

    pub fn label(self) -> &'static str {
        match self {
            AreaKind::Map => "Map",
            AreaKind::Campaign => "Campaign",
            AreaKind::Town => "Town",
            AreaKind::Hideout => "Hideout",
            AreaKind::Other => "Other",
        }
    }

    pub fn from_label(s: &str) -> Self {
        [AreaKind::Map, AreaKind::Campaign, AreaKind::Town, AreaKind::Hideout]
            .into_iter()
            .find(|k| k.label() == s)
            .unwrap_or(AreaKind::Other)
    }
}

/// `G3_11`, `G4_11_1b`, `C_G1_2` (Cruel).
fn is_campaign(id: &str) -> bool {
    let id = id.strip_prefix("C_").unwrap_or(id);
    id.strip_prefix('G')
        .and_then(|r| r.split_once('_'))
        .is_some_and(|(act, _)| !act.is_empty() && act.chars().all(|c| c.is_ascii_digit()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Character {
    pub name: String,
    pub class: String,
    pub level: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub area_id: String,
    pub seed: u64,
    /// Display name from the log; the area id until it arrives.
    pub name: String,
    pub kind: AreaKind,
    pub area_level: u32,
    pub first_entered: i64,
    /// Finished time, not counting a visit in progress.
    pub active_secs: i64,
    pub visits: u32,
    pub deaths: u32,
    /// Typed in by the user; only ever set from the database.
    pub loot: Option<Loot>,
}

/// Where the character is right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    pub name: String,
    pub kind: AreaKind,
    /// Index into `Session::runs`; `None` in a hideout or town, or if the
    /// run was deleted.
    pub run: Option<usize>,
    /// Start of the current stretch (entering, or AFK switching).
    pub since: i64,
    pub afk: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    pub started: i64,
    pub ended: Option<i64>,
    pub last_seen: i64,
    pub character: Option<Character>,
    pub runs: Vec<Run>,
    /// Finished time in hideouts and towns.
    pub paused_secs: i64,
    /// Finished time AFK, anywhere.
    pub afk_secs: i64,
    pub location: Option<Location>,
}

impl Session {
    fn new(ts: i64) -> Self {
        Self {
            started: ts,
            ended: None,
            last_seen: ts,
            character: None,
            runs: Vec::new(),
            paused_secs: 0,
            afk_secs: 0,
            location: None,
        }
    }

    /// A stable id across restarts: the start time.
    pub fn id(&self) -> i64 {
        self.started
    }

    pub fn run_key(&self, run: &Run) -> RunKey {
        RunKey {
            session: self.id(),
            area_id: run.area_id.clone(),
            seed: run.seed,
        }
    }

    /// The end time, or `now` while the session is live.
    pub fn end(&self, now: i64) -> i64 {
        match self.ended {
            Some(e) => e,
            None if now - self.last_seen > STALE_SECS => self.last_seen,
            None => now.max(self.last_seen),
        }
    }

    pub fn is_live(&self, now: i64) -> bool {
        self.ended.is_none() && now - self.last_seen <= STALE_SECS
    }

    /// The current stretch's length, if it's still going.
    fn open_visit(&self, now: i64) -> Option<(&Location, i64)> {
        let loc = self.location.as_ref()?;
        Some((loc, (self.end(now) - loc.since).max(0)))
    }

    pub fn run_secs(&self, idx: usize, now: i64) -> i64 {
        let base = self.runs.get(idx).map_or(0, |r| r.active_secs);
        match self.open_visit(now) {
            Some((loc, secs)) if !loc.afk && loc.run == Some(idx) => base + secs,
            _ => base,
        }
    }

    pub fn active_secs(&self, now: i64) -> i64 {
        let done: i64 = self.runs.iter().map(|r| r.active_secs).sum();
        match self.open_visit(now) {
            Some((loc, secs)) if !loc.afk && loc.run.is_some() => done + secs,
            _ => done,
        }
    }

    pub fn paused_secs(&self, now: i64) -> i64 {
        match self.open_visit(now) {
            Some((loc, secs)) if !loc.afk && loc.kind.pauses() => self.paused_secs + secs,
            _ => self.paused_secs,
        }
    }

    pub fn afk_secs(&self, now: i64) -> i64 {
        match self.open_visit(now) {
            Some((loc, secs)) if loc.afk => self.afk_secs + secs,
            _ => self.afk_secs,
        }
    }

    pub fn duration(&self, now: i64) -> i64 {
        (self.end(now) - self.started).max(0)
    }

    /// Ends the current stretch at `ts`, crediting its run, the pause or
    /// AFK.
    fn credit(&mut self, ts: i64) {
        let Some(loc) = &mut self.location else { return };
        let secs = (ts - loc.since).max(0);
        loc.since = ts;
        if loc.afk {
            self.afk_secs += secs;
        } else {
            match loc.run.and_then(|i| self.runs.get_mut(i)) {
                Some(run) => run.active_secs += secs,
                None if loc.kind.pauses() => self.paused_secs += secs,
                // A deleted run: its time counts nowhere.
                None => {}
            }
        }
    }

    fn leave(&mut self, ts: i64) {
        self.credit(ts);
        self.location = None;
    }

    fn set_afk(&mut self, ts: i64, afk: bool) {
        if self.location.as_ref().is_some_and(|l| l.afk != afk) {
            self.credit(ts);
            if let Some(loc) = &mut self.location {
                loc.afk = afk;
            }
        }
    }

    fn enter(&mut self, ts: i64, level: u32, area_id: &str, seed: u64) {
        self.leave(ts);
        let kind = AreaKind::classify(area_id);
        let run = if kind.pauses() {
            None
        } else if let Some(i) = self.runs.iter().position(|r| r.area_id == area_id && r.seed == seed) {
            self.runs[i].visits += 1;
            Some(i)
        } else {
            self.runs.push(Run {
                area_id: area_id.to_owned(),
                seed,
                name: area_id.to_owned(),
                kind,
                area_level: level,
                first_entered: ts,
                active_secs: 0,
                visits: 1,
                deaths: 0,
                loot: None,
            });
            Some(self.runs.len() - 1)
        };
        self.location = Some(Location {
            name: area_id.to_owned(),
            kind,
            run,
            since: ts,
            afk: false,
        });
    }

    fn close(&mut self, ts: i64) {
        let ts = ts.max(self.started);
        self.leave(ts);
        self.ended = Some(ts);
    }

    fn is_mine(&self, name: &str) -> bool {
        self.character.as_ref().is_none_or(|c| c.name == name)
    }
}

/// Feeds log lines in order and keeps every session seen so far.
#[derive(Debug, Default, Clone)]
pub struct Tracker {
    pub sessions: Vec<Session>,
    /// The next `Scene` names the area just generated.
    awaiting_scene: bool,
    last_ts: i64,
}

impl Tracker {
    pub fn feed(&mut self, line: LogLine) {
        let ts = line.ts;
        match line.event {
            Event::LogOpened => {
                // The game was restarted; a session left open crashed.
                let last = self.last_ts;
                self.close_open(last);
            }
            // Back at character select, or closing: play ran up to here.
            Event::LoginConnect | Event::GameClosing => self.close_open(ts),
            Event::AreaGenerated { level, area_id, seed } => {
                if self.open().is_none() {
                    self.sessions.push(Session::new(ts));
                }
                if let Some(s) = self.open() {
                    s.enter(ts, level, &area_id, seed);
                }
                self.awaiting_scene = true;
            }
            Event::Scene(name) => {
                if std::mem::take(&mut self.awaiting_scene)
                    && let Some(s) = self.open()
                    && let Some(loc) = &mut s.location
                {
                    if let Some(run) = loc.run.and_then(|i| s.runs.get_mut(i))
                        && run.name == run.area_id
                    {
                        run.name = name.clone();
                    }
                    loc.name = name;
                }
            }
            Event::LevelUp { name, class, level } => {
                if let Some(s) = self.open()
                    && s.is_mine(&name)
                {
                    s.character = Some(Character { name, class, level });
                }
            }
            Event::Slain { name } => {
                if let Some(s) = self.open()
                    && s.is_mine(&name)
                    && let Some(i) = s.location.as_ref().and_then(|l| l.run)
                {
                    s.runs[i].deaths += 1;
                }
            }
            Event::Afk(on) => {
                if let Some(s) = self.open() {
                    s.set_afk(ts, on);
                }
            }
            Event::Other => {}
        }
        if let Some(s) = self.open() {
            s.last_seen = s.last_seen.max(ts);
        }
        self.last_ts = self.last_ts.max(ts);
    }

    fn open(&mut self) -> Option<&mut Session> {
        self.sessions.last_mut().filter(|s| s.ended.is_none())
    }

    fn close_open(&mut self, ts: i64) {
        self.awaiting_scene = false;
        if let Some(s) = self.open() {
            s.close(ts);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(ts: i64, event: Event) -> LogLine {
        LogLine { ts, event }
    }

    fn area(id: &str, seed: u64) -> Event {
        Event::AreaGenerated { level: 70, area_id: id.into(), seed }
    }

    #[test]
    fn classifies_areas() {
        assert_eq!(AreaKind::classify("MapEpitaph"), AreaKind::Map);
        assert_eq!(AreaKind::classify("G3_11"), AreaKind::Campaign);
        assert_eq!(AreaKind::classify("G4_11_1b"), AreaKind::Campaign);
        assert_eq!(AreaKind::classify("C_G1_2"), AreaKind::Campaign);
        assert_eq!(AreaKind::classify("G3_town"), AreaKind::Town);
        assert_eq!(AreaKind::classify("HideoutMaze"), AreaKind::Hideout);
        assert_eq!(AreaKind::classify("Sanctum_1"), AreaKind::Other);
    }

    #[test]
    fn hideout_pauses_and_portal_back_merges() {
        let mut t = Tracker::default();
        t.feed(line(0, Event::LogOpened));
        t.feed(line(10, Event::LoginConnect));
        t.feed(line(20, area("HideoutMaze", 1)));
        t.feed(line(21, Event::Scene("Labyrinth Hideout".into())));
        t.feed(line(100, area("MapEpitaph", 42)));
        t.feed(line(101, Event::Scene("Epitaph".into())));
        t.feed(line(101, Event::Scene("Atlas".into()))); // UI scene, ignored
        t.feed(line(400, area("HideoutMaze", 1)));
        t.feed(line(460, area("MapEpitaph", 42))); // portal back in
        t.feed(line(500, area("HideoutMaze", 1)));
        t.feed(line(600, area("MapCrypt", 7)));
        t.feed(line(700, Event::GameClosing));

        assert_eq!(t.sessions.len(), 1);
        let s = &t.sessions[0];
        assert_eq!(s.started, 20);
        assert_eq!(s.ended, Some(700));
        assert_eq!(s.runs.len(), 2);
        assert_eq!(s.runs[0].name, "Epitaph");
        assert_eq!(s.runs[0].visits, 2);
        assert_eq!(s.runs[0].active_secs, 300 + 40);
        assert_eq!(s.runs[1].name, "MapCrypt");
        assert_eq!(s.runs[1].active_secs, 100);
        assert_eq!(s.paused_secs(1000), 80 + 60 + 100);
        assert_eq!(s.duration(1000), 680);
    }

    #[test]
    fn towns_pause_and_deaths_count() {
        let mut t = Tracker::default();
        t.feed(line(0, area("G3_town", 1)));
        t.feed(line(50, area("G3_11", 9)));
        t.feed(line(60, Event::LevelUp { name: "Me".into(), class: "Titan".into(), level: 40 }));
        t.feed(line(70, Event::Slain { name: "Me".into() }));
        t.feed(line(71, Event::Slain { name: "Someone".into() }));
        t.feed(line(72, area("G3_11", 9)));
        let s = &t.sessions[0];
        assert_eq!(s.runs.len(), 1);
        assert_eq!(s.runs[0].deaths, 1);
        assert_eq!(s.character.as_ref().unwrap().level, 40);
        // Live: the open visit counts up to `now`.
        assert_eq!(s.run_secs(0, 100), 22 + 28);
        assert!(s.is_live(100));
        assert_eq!(s.paused_secs(100), 50);
    }

    #[test]
    fn login_and_crash_split_sessions() {
        let mut t = Tracker::default();
        t.feed(line(0, area("MapA", 1)));
        t.feed(line(30, Event::Other));
        // Crash: no closing line, the log just reopens later.
        t.feed(line(5000, Event::LogOpened));
        t.feed(line(5010, Event::LoginConnect));
        t.feed(line(5020, area("MapB", 2)));
        t.feed(line(5100, Event::LoginConnect)); // back to character select
        t.feed(line(5200, area("G1_1", 3)));
        assert_eq!(t.sessions.len(), 3);
        assert_eq!(t.sessions[0].ended, Some(30));
        assert_eq!(t.sessions[0].runs[0].active_secs, 30);
        assert_eq!(t.sessions[1].runs[0].active_secs, 80);
        assert_eq!(t.sessions[2].started, 5200);
    }

    #[test]
    fn afk_pauses_the_run() {
        let mut t = Tracker::default();
        t.feed(line(0, area("G5_7", 1)));
        t.feed(line(100, Event::Afk(true)));
        t.feed(line(400, Event::Afk(false)));
        t.feed(line(450, Event::Afk(true)));
        let s = &t.sessions[0];
        assert_eq!(s.run_secs(0, 460), 150);
        assert_eq!(s.afk_secs(460), 310);
        t.feed(line(1000, Event::GameClosing));
        let s = &t.sessions[0];
        assert_eq!(s.runs[0].active_secs, 150);
        assert_eq!(s.afk_secs(2000), 850);
    }

    #[test]
    fn stale_session_stops_counting() {
        let mut t = Tracker::default();
        t.feed(line(0, area("MapA", 1)));
        let s = &t.sessions[0];
        assert!(!s.is_live(STALE_SECS + 1));
        assert_eq!(s.run_secs(0, 10 * STALE_SECS), 0);
    }
}
