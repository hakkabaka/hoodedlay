//! Map pace and recorded loot, grouped by layout and area level.

use std::collections::BTreeMap;

use crate::runs::watch::Snapshot;
use crate::runs::{AreaKind, Currency, Session};

#[derive(Default)]
pub(super) struct Stats {
    pub name: String,
    pub count: usize,
    pub median: i64,
    pub best: i64,
    pub deaths: u64,
    seconds: i64,
    loot: BTreeMap<&'static str, (usize, f64)>,
}

impl Stats {
    pub fn rate(&self, currency: Currency) -> Option<(usize, f64)> {
        let &(entries, amount) = self.loot.get(currency.short())?;
        Some((entries, amount * 3600.0 / self.seconds as f64))
    }
}

type Rows = BTreeMap<(String, u32), Stats>;

/// Reuse the same history between repaints and the overlay. A session can
/// become stale without the worker publishing a new snapshot.
#[derive(Default)]
pub(super) struct Cache {
    revision: Option<u64>,
    scope: Option<i64>,
    live: bool,
    rows: Rows,
}

impl Cache {
    pub fn get(&mut self, snap: &Snapshot, scope: Option<i64>, now: i64) -> &Rows {
        let sessions = &snap.sessions;
        let live = sessions.last().is_some_and(|s| s.is_live(now));
        if self.revision != Some(snap.history_revision) || self.scope != scope || self.live != live {
            self.rows = summarize(sessions, scope, now);
            self.revision = Some(snap.history_revision);
            self.scope = scope;
            self.live = live;
        }
        &self.rows
    }
}

fn summarize(sessions: &[Session], scope: Option<i64>, now: i64) -> Rows {
    let mut groups = BTreeMap::new();
    for session in sessions.iter().filter(|s| scope.is_none_or(|id| id == s.id())) {
        let current = session.location.as_ref().and_then(|loc| loc.run);
        for (i, run) in session.runs.iter().enumerate() {
            if run.kind != AreaKind::Map || (current == Some(i) && session.is_live(now)) {
                continue;
            }
            let secs = session.run_secs(i, now);
            if secs <= 0 {
                continue;
            }
            let (stats, times) = groups
                .entry((run.area_id.as_str(), run.area_level))
                .or_insert_with(|| (Stats::default(), Vec::new()));
            if stats.name.is_empty() || run.name != run.area_id {
                stats.name.clone_from(&run.name);
            }
            stats.seconds += secs;
            stats.deaths += u64::from(run.deaths);
            times.push(secs);
            if let Some(loot) = &run.loot
                && loot.amount > 0.0
            {
                let entry = stats.loot.entry(loot.currency.short()).or_default();
                entry.0 += 1;
                entry.1 += loot.amount;
            }
        }
    }
    groups
        .into_iter()
        .map(|((id, level), (mut stats, mut times))| {
            times.sort_unstable();
            let n = times.len();
            stats.count = n;
            stats.best = times[0];
            stats.median = (times[(n - 1) / 2] + times[n / 2]) / 2;
            ((id.to_owned(), level), stats)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client_log::{Event, LogLine};
    use crate::runs::{Loot, STALE_SECS, Tracker};

    use crate::runs::watch::Status;
    use std::sync::Arc;

    fn history() -> Snapshot {
        let mut tracker = Tracker::default();
        let area = |id: &str, level, seed| Event::AreaGenerated {
            level,
            area_id: id.into(),
            seed,
        };
        for (ts, event) in [
            (0, area("MapA", 80, 1)),
            (20, Event::Afk(true)),
            (80, Event::Afk(false)),
            (120, area("HideoutA", 80, 1)),
            (140, area("MapA", 80, 1)),
            (200, area("MapA", 80, 2)),
            (260, area("MapA", 81, 3)),
            (300, area("G3_11", 80, 4)),
            (400, Event::GameClosing),
            (500, area("MapA", 80, 5)),
            (510, area("MapB", 80, 6)),
            (510, area("MapA", 80, 7)),
            (550, Event::Other),
        ] {
            tracker.feed(LogLine { ts, event });
        }
        let runs = &mut tracker.sessions[0].runs;
        runs[0].loot = Some(Loot {
            amount: 5.0,
            ..Default::default()
        });
        runs[1].loot = Some(Loot {
            amount: 1.0,
            currency: Currency::Divine,
            ..Default::default()
        });
        runs[1].deaths = 2;
        Snapshot {
            sessions: Arc::new(tracker.sessions),
            history_revision: 0,
            path: None,
            status: Status::Watching,
            db_error: None,
        }
    }

    #[test]
    fn map_table_switches_scope_and_currency() {
        use egui_kittest::kittest::Queryable;
        let snap = history();
        let mut view = super::super::MapView::default();
        let mut harness = egui_kittest::Harness::builder()
            .with_size([740.0, 360.0])
            .build_ui(|ui| view.ui(ui, &snap, 0, 550));
        harness.run();
        harness.get_by_label("1/3");
        harness.get_by_label("Selected session").click();
        harness.run();
        harness.get_by_label("1/2");
        harness.get_by_label("Currency").click();
        harness.run();
        harness.get_by_label("div").click();
        harness.run();
        harness.get_by_label("div/h");
        harness.get_by_label("20");
    }

    #[test]
    fn groups_by_level_and_uses_active_time_across_all_runs() {
        let rows = summarize(&history().sessions, Some(0), 550);
        assert_eq!(rows.len(), 2);
        let row = &rows[&("MapA".into(), 80)];
        assert_eq!((row.count, row.best, row.median, row.deaths), (2, 60, 90, 2));
        assert_eq!(row.rate(Currency::Exalted), Some((1, 100.0)));
        assert_eq!(row.rate(Currency::Divine), Some((1, 20.0)));
        assert_eq!(row.rate(Currency::Chaos), None);
    }

    #[test]
    fn skips_live_and_zero_time_runs_and_refreshes_when_stale() {
        let mut cache = Cache::default();
        let sessions = history();
        let rows = cache.get(&sessions, None, 550);
        assert_eq!(rows.len(), 2);
        let key = ("MapA".into(), 80);
        assert_eq!((rows[&key].count, rows[&key].median), (3, 60));
        let stale = 551 + STALE_SECS;
        assert_eq!(cache.get(&sessions, None, stale)[&key].median, 50);
        assert_eq!(cache.get(&sessions, Some(500), stale)[&key].count, 2);
        let mut edited = sessions.clone();
        edited.history_revision += 1;
        Arc::make_mut(&mut edited.sessions)[1].runs[0].deaths = 3;
        assert_eq!(cache.get(&edited, Some(500), stale)[&key].deaths, 3);
    }
}
