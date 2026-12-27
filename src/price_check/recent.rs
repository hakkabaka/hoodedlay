//! Session-only snapshots. Reopening a check never contacts the trade site.
use super::{PriceCheck, Results, Search, ago, egui};
use crate::item::Item;

const LIMIT: usize = 12;

pub(super) struct Check {
    title: String,
    input: String,
    item: Item,
    filters: Search,
    status: &'static str,
    results: Results,
}

impl PriceCheck {
    pub(super) fn cached_results(&self) -> Option<Results> {
        let filters = self.search.as_ref()?;
        let check = self.recent.iter().find(|c| {
            c.input == self.input
                && c.filters == *filters
                && c.status == self.status
                && c.results.league == self.league
        })?;
        let mut results = check.results.clone();
        results.cached = true;
        Some(results)
    }

    pub(super) fn remember(&mut self, results: &Results) {
        let (Some(item), Some(filters), Some(title)) = (&self.item, &self.search, self.title())
        else {
            return;
        };
        // Refreshing an identical query replaces its previous snapshot.
        self.recent.retain(|c| {
            !(c.input == self.input
                && c.filters == *filters
                && c.status == self.status
                && c.results.league == results.league)
        });
        self.recent.push_front(Check {
            title,
            input: self.input.clone(),
            item: item.clone(),
            filters: filters.clone(),
            status: self.status,
            results: results.clone(),
        });
        self.recent.truncate(LIMIT);
    }

    pub(super) fn restore(&mut self, index: usize) {
        if self.pending.is_some() {
            return;
        }
        let Some(check) = self.recent.get(index) else {
            return;
        };
        self.repaint.notify();
        self.input.clone_from(&check.input);
        self.item = Some(check.item.clone());
        self.search = Some(check.filters.clone());
        self.status = check.status;
        self.league.clone_from(&check.results.league);
        self.results = Some(Ok(check.results.clone()));
        self.message = None;
    }

    pub(super) fn recent_ui(&mut self, ui: &mut egui::Ui) {
        if self.recent.is_empty() {
            return;
        }
        let now = crate::auth::now_unix();
        ui.menu_button(format!("Recent ({})", self.recent.len()), |ui| {
            ui.set_max_width(360.0);
            ui.weak("Saved this session. Open without searching again.");
            ui.separator();
            let mut selected = None;
            egui::ScrollArea::vertical()
                .max_height(280.0)
                .show(ui, |ui| {
                    for (i, check) in self.recent.iter().enumerate() {
                        let r = &check.results;
                        let age = ago(now.saturating_sub(r.checked));
                        let label =
                            format!("{}\n{} · {} listed · {age}", check.title, r.league, r.total);
                        if ui.button(label).clicked() {
                            selected = Some(i);
                        }
                    }
                });
            if let Some(i) = selected {
                self.restore(i);
                ui.close();
            }
            ui.separator();
            if ui.button("Clear recent checks").clicked() {
                self.recent.clear();
                ui.close();
            }
        });
    }
}
