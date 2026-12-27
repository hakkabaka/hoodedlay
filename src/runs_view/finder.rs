//! Search across saved sessions. Only materialize the visible page of widgets.
use super::{fmt_amount, fmt_duration, fmt_local};
use crate::runs::{AreaKind, RunKey, watch::Snapshot};
use eframe::egui;

const PAGE: usize = 20;

#[derive(Default, PartialEq, Clone)]
struct Filter {
    query: String,
    maps: bool,
    deaths: bool,
    loot: bool,
}

#[derive(Default)]
pub(super) struct Finder {
    filter: Filter,
    indexed: Option<(u64, Filter)>,
    hits: Vec<(usize, usize)>,
    page: usize,
}

impl Finder {
    fn refresh(&mut self, snap: &Snapshot) {
        if self.indexed.as_ref().is_some_and(|(revision, filter)| {
            *revision == snap.history_revision && filter == &self.filter
        }) {
            return;
        }
        let query = self.filter.query.to_lowercase();
        let words: Vec<_> = query.split_whitespace().collect();
        self.hits.clear();
        for (si, s) in snap.sessions.iter().enumerate().rev() {
            let who = s
                .character
                .as_ref()
                .map(|c| format!("{} {}", c.name, c.class).to_lowercase())
                .unwrap_or_default();
            for (ri, r) in s.runs.iter().enumerate().rev() {
                if (self.filter.maps && r.kind != AreaKind::Map)
                    || (self.filter.deaths && r.deaths == 0)
                    || (self.filter.loot && !r.loot.as_ref().is_some_and(|l| l.amount > 0.0))
                {
                    continue;
                }
                if !words.is_empty() {
                    let note = r.loot.as_ref().map_or("", |l| l.note.as_str());
                    let text = format!("{} {} {note}", r.name, r.area_id).to_lowercase();
                    if !words
                        .iter()
                        .all(|word| text.contains(word) || who.contains(word))
                    {
                        continue;
                    }
                }
                self.hits.push((si, ri));
            }
        }
        if self
            .indexed
            .as_ref()
            .is_none_or(|(_, filter)| filter != &self.filter)
        {
            self.page = 0;
        }
        self.page = self.page.min(self.hits.len().saturating_sub(1) / PAGE);
        self.indexed = Some((snap.history_revision, self.filter.clone()));
    }

    pub(super) fn ui(&mut self, ui: &mut egui::Ui, snap: &Snapshot, now: i64) -> Option<RunKey> {
        ui.horizontal_wrapped(|ui| {
            let label = ui.label("All sessions");
            ui.add(
                egui::TextEdit::singleline(&mut self.filter.query)
                    .desired_width((ui.available_width() - 80.0).clamp(120.0, 390.0))
                    .hint_text("Area, character, class or loot note"),
            )
            .labelled_by(label.id);
            if ui.button("Reset").clicked() {
                self.filter = Filter::default();
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.filter.maps, "Maps only");
            ui.checkbox(&mut self.filter.deaths, "With deaths");
            ui.checkbox(&mut self.filter.loot, "With loot value");
        });
        self.refresh(snap);
        if self.hits.is_empty() {
            ui.weak("No matching runs. Try fewer words or reset the filters.");
            return None;
        }
        let pages = self.hits.len().div_ceil(PAGE);
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!("{} matching runs", self.hits.len()));
            if pages > 1 {
                if ui
                    .add_enabled(self.page > 0, egui::Button::new("Previous"))
                    .clicked()
                {
                    self.page -= 1;
                }
                ui.label(format!("Page {} of {pages}", self.page + 1));
                if ui
                    .add_enabled(self.page + 1 < pages, egui::Button::new("Next"))
                    .clicked()
                {
                    self.page += 1;
                }
            }
        });
        let mut open = None;
        egui::ScrollArea::vertical()
            .id_salt(("finder", self.page))
            .auto_shrink(false)
            .show(ui, |ui| {
                for &(si, ri) in self.hits.iter().skip(self.page * PAGE).take(PAGE) {
                    let s = &snap.sessions[si];
                    let r = &s.runs[ri];
                    ui.push_id((si, ri), |ui| {
                        ui.separator();
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .button("Open")
                                .on_hover_text("Jump to this run in its session")
                                .clicked()
                            {
                                open = Some(s.run_key(r));
                            }
                            ui.strong(&r.name);
                            ui.weak(format!(
                                "Lv {} · {} · {} deaths",
                                r.area_level,
                                fmt_duration(s.run_secs(ri, now)),
                                r.deaths
                            ));
                            if let Some(l) = &r.loot
                                && l.amount > 0.0
                            {
                                ui.strong(format!(
                                    "{} {}",
                                    fmt_amount(l.amount),
                                    l.currency.short()
                                ));
                            }
                        });
                        ui.horizontal_wrapped(|ui| {
                            ui.weak(fmt_local(r.first_entered, "%Y-%m-%d %H:%M"));
                            if let Some(c) = &s.character {
                                ui.label(format!("{} · {}", c.name, c.class));
                            }
                            if let Some(l) = &r.loot
                                && !l.note.is_empty()
                            {
                                ui.add(egui::Label::new(&l.note).truncate())
                                    .on_hover_text(&l.note);
                            }
                        });
                    });
                }
            });
        open
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        client_log::{Event, LogLine},
        runs::{Character, Loot, Tracker, watch::Status},
    };
    use egui_kittest::kittest::Queryable;
    use std::sync::Arc;

    fn fixture() -> Snapshot {
        let mut tracker = Tracker::default();
        for ts in [10, 100] {
            tracker.feed(LogLine {
                ts,
                event: Event::LoginConnect,
            });
            tracker.feed(LogLine {
                ts,
                event: Event::AreaGenerated {
                    level: 78,
                    area_id: "MapCrypt".into(),
                    seed: ts as u64,
                },
            });
        }
        let first = &mut tracker.sessions[0];
        first.character = Some(Character {
            name: "Luna".into(),
            class: "Witch".into(),
            level: 83,
        });
        first.runs[0].loot = Some(Loot {
            amount: 2.0,
            note: "Gold ring".into(),
            ..Default::default()
        });
        Snapshot {
            path: None,
            status: Status::Watching,
            sessions: Arc::new(tracker.sessions),
            history_revision: 1,
            db_error: None,
        }
    }

    #[test]
    fn combines_terms_and_refreshes_after_edits() {
        let mut snap = fixture();
        let mut f = Finder::default();
        f.refresh(&snap);
        assert_eq!(f.hits, [(1, 0), (0, 0)]);
        f.filter.query = "LUNA crypt Ring".into();
        f.filter.maps = true;
        f.filter.loot = true;
        f.refresh(&snap);
        assert_eq!(f.hits, [(0, 0)]);
        f.filter.deaths = true;
        f.refresh(&snap);
        assert!(f.hits.is_empty());
        Arc::make_mut(&mut snap.sessions)[0].runs[0].deaths = 1;
        snap.history_revision += 1;
        f.refresh(&snap);
        assert_eq!(f.hits, [(0, 0)]);
    }

    #[test]
    fn opens_correct_run_in_older_session() {
        let snap = fixture();
        let mut f = Finder::default();
        let mut opened = None;
        let mut harness = egui_kittest::Harness::builder()
            .with_size([700.0, 400.0])
            .build_ui(|ui| {
                if let Some(key) = f.ui(ui, &snap, 110) {
                    opened = Some(key);
                }
            });
        harness.run();
        harness.get_by_label("With loot value").click();
        harness.run();
        harness.get_by_label("Open").click();
        harness.run();
        drop(harness);
        assert_eq!(opened.unwrap().session, 10);
    }
}
