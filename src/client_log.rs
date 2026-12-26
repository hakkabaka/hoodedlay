//! Parser for the game's `Client.txt` log. Read-only: we never write to it.
//!
//! Lines look like
//! `2026/12/25 15:33:41 14790253 f00ba4 [DEBUG Client 316] Generating level 40 area "G3_8" with seed 2088310966`.
//! Only the message after the `[… Client N]` tag is matched, and always from
//! its start, so chat lines (`#name: …`, `$name: …`) can't fake an event.

use chrono::{Local, NaiveDate, NaiveDateTime, TimeZone};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The game started and opened the log.
    LogOpened,
    /// Connecting to the login server: a fresh login, before a character is
    /// picked.
    LoginConnect,
    /// The client is loading an area instance. Same id and seed means the
    /// same instance (portal back in, respawn).
    AreaGenerated {
        level: u32,
        area_id: String,
        seed: u64,
    },
    /// `[SCENE] Set Source [Apex of Filth]`: the display name follows the
    /// area generation. Also fires for UI scenes like "Atlas".
    Scene(String),
    LevelUp {
        name: String,
        class: String,
        level: u32,
    },
    Slain {
        name: String,
    },
    /// `AFK mode is now ON/OFF`. The game turns it on after a while idle.
    Afk(bool),
    GameClosing,
    /// Any other timestamped line. It still shows the game is running.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    /// Unix seconds. The log writes local wall-clock time.
    pub ts: i64,
    pub event: Event,
}

/// Converts the log's local timestamps, caching the UTC offset per hour.
#[derive(Default)]
pub struct LineParser {
    /// (date-hour key, offset in seconds)
    offset_cache: Option<(i64, i64)>,
    utc: bool,
}

impl LineParser {
    /// Treats log time as UTC. For tests, so they don't depend on the
    /// machine's time zone.
    #[cfg(test)]
    pub fn utc() -> Self {
        Self { offset_cache: None, utc: true }
    }

    pub fn parse(&mut self, line: &str) -> Option<LogLine> {
        let line = line.trim_end_matches(['\r', '\n']);
        let naive = parse_timestamp(line.get(..19)?)?;
        let ts = self.unix_secs(naive);
        let rest = line.get(19..)?.trim_start();
        if rest.starts_with("***** LOG FILE OPENING") {
            return Some(LogLine { ts, event: Event::LogOpened });
        }
        let event = message(rest).map_or(Event::Other, parse_message);
        Some(LogLine { ts, event })
    }

    fn unix_secs(&mut self, naive: NaiveDateTime) -> i64 {
        let local = naive.and_utc().timestamp();
        if self.utc {
            return local;
        }
        let key = local.div_euclid(3600);
        if let Some((k, off)) = self.offset_cache
            && k == key
        {
            return local - off;
        }
        // `earliest` picks one side of an ambiguous DST hour; a skipped
        // hour falls back to treating the time as UTC.
        let off = Local
            .from_local_datetime(&naive)
            .earliest()
            .map_or(0, |dt| local - dt.timestamp());
        self.offset_cache = Some((key, off));
        local - off
    }
}

/// `2026/12/25 15:33:41`
fn parse_timestamp(s: &str) -> Option<NaiveDateTime> {
    let b = s.as_bytes();
    if b.len() != 19 || b[4] != b'/' || b[7] != b'/' || b[10] != b' ' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| s.get(r)?.parse::<u32>().ok();
    NaiveDate::from_ymd_opt(num(0..4)? as i32, num(5..7)?, num(8..10)?)?
        .and_hms_opt(num(11..13)?, num(14..16)?, num(17..19)?)
}

/// The text after the `[INFO Client 316] ` tag.
fn message(rest: &str) -> Option<&str> {
    let start = rest.find(" Client ")?;
    let close = rest[start..].find("] ")? + start;
    Some(&rest[close + 2..])
}

fn parse_message(msg: &str) -> Event {
    if let Some(v) = msg.strip_prefix("Generating level ") {
        return parse_generating(v).unwrap_or(Event::Other);
    }
    if let Some(v) = msg.strip_prefix("[SCENE] Set Source [") {
        let name = v.strip_suffix(']').unwrap_or(v);
        return match name {
            "(null)" | "(unknown)" | "" => Event::Other,
            _ => Event::Scene(name.to_owned()),
        };
    }
    if let Some(v) = msg.strip_prefix("Async connecting to ") {
        // `par.login.pathofexile2.com:21272`
        return if v.contains(".login.") || v.starts_with("login.") {
            Event::LoginConnect
        } else {
            Event::Other
        };
    }
    if msg.starts_with("Closing game gracefully") {
        return Event::GameClosing;
    }
    if let Some(v) = msg.strip_prefix(": ") {
        return parse_system(v).unwrap_or(Event::Other);
    }
    Event::Other
}

/// `40 area "G3_8" with seed 2088310966`
fn parse_generating(v: &str) -> Option<Event> {
    let (level, rest) = v.split_once(" area \"")?;
    let (area_id, rest) = rest.split_once('"')?;
    let seed = rest.trim().strip_prefix("with seed ")?.trim();
    Some(Event::AreaGenerated {
        level: level.trim().parse().ok()?,
        area_id: area_id.to_owned(),
        seed: seed.parse().ok()?,
    })
}

/// `DDDregus (Titan) is now level 39` or `DDDregus has been slain.`
fn parse_system(v: &str) -> Option<Event> {
    if v.starts_with("AFK mode is now ON") {
        return Some(Event::Afk(true));
    }
    if v.starts_with("AFK mode is now OFF") {
        return Some(Event::Afk(false));
    }
    let valid_name = |n: &str| !n.is_empty() && !n.contains(' ');
    if let Some(name) = v.strip_suffix(" has been slain.") {
        return valid_name(name).then(|| Event::Slain { name: name.to_owned() });
    }
    let (who, level) = v.split_once(" is now level ")?;
    let (name, class) = who.split_once(" (")?;
    let class = class.strip_suffix(')')?;
    let level = level.trim().parse().ok()?;
    valid_name(name).then(|| Event::LevelUp {
        name: name.to_owned(),
        class: class.to_owned(),
        level,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(line: &str) -> Event {
        LineParser::utc().parse(line).unwrap().event
    }

    #[test]
    fn parses_area_and_scene() {
        assert_eq!(
            ev("2026/12/25 15:33:41 14790253 2caa1679 [DEBUG Client 316] Generating level 40 area \"G3_8\" with seed 2088310966"),
            Event::AreaGenerated { level: 40, area_id: "G3_8".into(), seed: 2088310966 }
        );
        assert_eq!(
            ev("2026/12/25 15:33:41 14790805 [INFO Client 316] [SCENE] Set Source [The Drowned City]"),
            Event::Scene("The Drowned City".into())
        );
        assert_eq!(ev("2026/12/25 15:33:41 14790803 [INFO Client 316] [SCENE] Set Source [(null)]"), Event::Other);
    }

    #[test]
    fn parses_session_markers() {
        assert_eq!(ev("2026/12/19 23:03:44 ***** LOG FILE OPENING *****"), Event::LogOpened);
        assert_eq!(
            ev("2026/12/26 23:32:47 14219862 [INFO Client 312] Async connecting to par.login.pathofexile2.com:21272"),
            Event::LoginConnect
        );
        assert_eq!(ev("2026/12/19 23:11:05 3669026 [INFO Client 308] Closing game gracefully"), Event::GameClosing);
    }

    #[test]
    fn parses_character_messages() {
        assert_eq!(
            ev("2026/12/25 15:37:35 15024544 [INFO Client 316] : DDDregus (Titan) is now level 39"),
            Event::LevelUp { name: "DDDregus".into(), class: "Titan".into(), level: 39 }
        );
        assert_eq!(
            ev("2026/12/25 15:46:09 15538919 [INFO Client 316] : DDDregus has been slain."),
            Event::Slain { name: "DDDregus".into() }
        );
        assert_eq!(ev("2026/12/25 15:46:09 1 [INFO Client 316] : AFK mode is now OFF."), Event::Afk(false));
        assert_eq!(
            ev("2026/12/25 16:58:59 1 [INFO Client 316] : AFK mode is now ON. Autoreply \"This player is AFK.\""),
            Event::Afk(true)
        );
        assert_eq!(ev("2026/12/25 15:46:09 1 [INFO Client 316] : 8 Items identified"), Event::Other);
    }

    #[test]
    fn chat_cannot_fake_events() {
        assert_eq!(
            ev("2026/12/25 15:46:09 1 [INFO Client 316] $troll: Generating level 99 area \"MapX\" with seed 1"),
            Event::Other
        );
        assert_eq!(ev("2026/12/25 15:46:09 1 [INFO Client 316] #troll: : Foo (Witch) is now level 99"), Event::Other);
    }

    #[test]
    fn timestamps_and_junk() {
        let mut p = LineParser::utc();
        let a = p.parse("1970/01/01 00:01:00 1 [INFO Client 1] x").unwrap();
        assert_eq!(a.ts, 60);
        assert!(p.parse("not a log line").is_none());
        assert!(p.parse("").is_none());
    }
}
