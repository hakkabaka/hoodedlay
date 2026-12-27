//! Runs view: play sessions from Client.txt (kept in the run database), the
//! maps and zones in each with their time, and a loot value the user types in.

mod finder;
mod maps;

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::time::Duration;

use chrono::{Local, TimeZone};
use eframe::egui;

use crate::runs::watch::{Command, RunsWorker, Snapshot, Status};
use crate::runs::{AreaKind, Currency, Loot, Run, RunKey, Session};

/// The last delete, so it can be undone.
enum Deleted {
    Session(i64),
    Run(RunKey),
}

#[derive(Default, PartialEq)]
enum Ranking {
    #[default]
    MostPlayed,
    Fastest,
    Loot,
}

#[derive(Default, PartialEq)]
enum Tab {
    #[default]
    History,
    Maps,
    Find,
}

#[derive(Default)]
struct MapView {
    session_only: bool,
    currency: Currency,
    ranking: Ranking,
    history: maps::Cache,
    session: maps::Cache,
}

pub struct RunsView {
    tab: Tab,
    finder: finder::Finder,
    found_run: Option<RunKey>,
    scroll_to_found: bool,
    maps: MapView,
    pub(crate) repaint: crate::repaint::Repaints,
    worker: RunsWorker,
    /// Session id; `None` follows the newest session.
    selected: Option<i64>,
    /// `Some` while the log path is being edited.
    path_input: Option<String>,
    /// Loot typed but not yet back from the database, so a drag doesn't
    /// flicker while the write round-trips.
    pending: HashMap<RunKey, Option<Loot>>,
    /// The run whose note is open in the big editor.
    editing_note: Option<RunKey>,
    /// Focus the note editor on the frame it opens.
    focus_note: bool,
    last_deleted: Option<(Deleted, String)>,
}

impl RunsView {
    pub fn new(ctx: egui::Context) -> Self {
        let repaint = crate::repaint::Repaints::new(ctx);
        let wake = repaint.clone();
        Self {
            tab: Tab::default(),
            finder: finder::Finder::default(),
            found_run: None,
            scroll_to_found: false,
            maps: MapView::default(),
            repaint,
            worker: RunsWorker::spawn(move || wake.notify()),
            selected: None,
            path_input: None,
            pending: HashMap::new(),
            editing_note: None,
            focus_note: false,
            last_deleted: None,
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let snap = self.worker.snapshot();
        let now = chrono::Utc::now().timestamp();
        self.pending.retain(|key, loot| stored_loot(&snap.sessions, key) != Some(loot.clone()));

        self.log_bar(ui, &snap);
        match &snap.status {
            Status::NotFound => {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    "Couldn't find Client.txt. Set its path above: it's in the game's install folder, under logs/.",
                );
            }
            Status::Loading => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Reading the game log…");
                });
            }
            Status::Error(e) => {
                ui.colored_label(ui.visuals().error_fg_color, format!("Can't read the log: {e}"));
            }
            Status::Watching => {}
        }
        if let Some(e) = &snap.db_error {
            ui.colored_label(ui.visuals().error_fg_color, e);
        }
        self.undo_bar(ui);
        ui.separator();

        if snap.sessions.is_empty() {
            ui.label("No sessions yet. Log in to a character and they'll show up here.");
            return;
        }
        let session = self
            .selected
            .and_then(|id| snap.sessions.iter().find(|s| s.id() == id))
            .unwrap_or_else(|| snap.sessions.last().expect("not empty"));
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.tab, Tab::History, "Run history");
            ui.selectable_value(&mut self.tab, Tab::Maps, "Map stats");
            ui.selectable_value(&mut self.tab, Tab::Find, "Find runs");
        });
        if self.tab == Tab::Find {
            if let Some(key) = self.finder.ui(ui, &snap, now) {
                self.selected = Some(key.session);
                self.found_run = Some(key);
                self.scroll_to_found = true;
                self.tab = Tab::History;
                ui.ctx().request_repaint();
            }
            if snap.sessions.last().is_some_and(|s| s.is_live(now)) {
                ui.ctx().request_repaint_after(Duration::from_secs(1));
            }
            return;
        }
        self.session_picker(ui, &snap.sessions, session, now);
        self.summary(ui, session, now);
        ui.separator();
        if self.tab == Tab::Maps {
            self.maps.ui(ui, &snap, session.id(), now);
        } else {
            egui::ScrollArea::both().id_salt("run_history").auto_shrink(false).show(ui, |ui| {
                self.runs_table(ui, session, now);
            });
            self.scroll_to_found = false;
        }

        if session.is_live(now) {
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
    }

    /// The compact run timer for the overlay: where you are, this run's
    /// time, and the session so far.
    pub fn overlay_ui(&mut self, ui: &mut egui::Ui) {
        let snap = self.worker.snapshot();
        let now = chrono::Utc::now().timestamp();
        match &snap.status {
            Status::Watching => {}
            Status::Loading => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Reading the game log…");
                });
                return;
            }
            Status::NotFound => {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    "Client.txt not found. Set it in the app's Runs tab.",
                );
                return;
            }
            Status::Error(e) => {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    format!("Can't read the log: {e}"),
                );
                return;
            }
        }
        let Some(s) = snap.sessions.last().filter(|s| s.is_live(now)) else {
            ui.weak("No session in progress. It starts when you enter an area.");
            return;
        };
        ui.ctx().request_repaint_after(Duration::from_secs(1));

        match &s.location {
            Some(loc) if loc.afk => {
                ui.label(format!("AFK in {}", loc.name));
                ui.weak("Timer paused");
            }
            Some(loc) if loc.kind.pauses() => {
                ui.label(format!("In {}", loc.name));
                ui.weak(format!(
                    "Timer paused for {}",
                    fmt_duration((now - loc.since).max(0))
                ));
            }
            Some(loc) => match loc.run {
                Some(i) => {
                    ui.label(format!("{} ({})", loc.name, loc.kind.label()));
                    ui.label(
                        egui::RichText::new(fmt_duration(s.run_secs(i, now)))
                            .heading()
                            .strong(),
                    );
                    if let Some(run) = s.runs.get(i)
                        && run.kind == AreaKind::Map
                        && let Some(stats) = self
                            .maps
                            .history
                            .get(&snap, None, now)
                            .get(&(run.area_id.clone(), run.area_level))
                    {
                        let delta = s.run_secs(i, now) - stats.median;
                        let pace = if delta <= 0 { "to median" } else { "over median" };
                        ui.weak(format!(
                            "{} {pace} ({} {})",
                            fmt_duration(delta.abs()),
                            stats.count,
                            if stats.count == 1 { "run" } else { "runs" }
                        ));
                    }
                }
                None => {
                    ui.weak(format!("In {} (deleted run, not timed)", loc.name));
                }
            },
            None => {
                ui.weak("Waiting for the first area…");
            }
        }

        ui.separator();
        let maps: Vec<usize> = (0..s.runs.len())
            .filter(|&i| s.runs[i].kind == AreaKind::Map)
            .collect();
        ui.label(format!(
            "Session {} · in zones {}",
            fmt_duration(s.duration(now)),
            fmt_duration(s.active_secs(now))
        ));
        if !maps.is_empty() {
            let total: i64 = maps.iter().map(|&i| s.run_secs(i, now)).sum();
            ui.label(format!(
                "{} maps, avg {}",
                maps.len(),
                fmt_duration(total / maps.len() as i64)
            ));
        }
        let deaths: u32 = s.runs.iter().map(|r| r.deaths).sum();
        if deaths > 0 {
            ui.label(format!("{deaths} deaths"));
        }
        let totals = self.loot_totals(s);
        let hours = s.duration(now) as f64 / 3600.0;
        if !totals.is_empty() && hours >= 0.05 {
            let rate: Vec<String> = totals
                .iter()
                .map(|(c, a)| format!("{} {c}", fmt_amount(a / hours)))
                .collect();
            ui.label(format!("Loot {} per hour", rate.join(" + ")));
        }
    }

    /// Typed-in loot for a session, per currency.
    fn loot_totals(&self, s: &Session) -> BTreeMap<&'static str, f64> {
        let mut totals = BTreeMap::new();
        for run in &s.runs {
            if let Some(l) = self.loot_of(&s.run_key(run), run)
                && l.amount > 0.0
            {
                *totals.entry(l.currency.short()).or_default() += l.amount;
            }
        }
        totals
    }

    /// What the row shows: a pending edit, else the stored value.
    fn loot_of(&self, key: &RunKey, run: &Run) -> Option<Loot> {
        match self.pending.get(key) {
            Some(p) => p.clone(),
            None => run.loot.clone(),
        }
    }

    fn log_bar(&mut self, ui: &mut egui::Ui, snap: &Snapshot) {
        ui.horizontal(|ui| {
            ui.label("Game log:");
            match &mut self.path_input {
                None => {
                    let shown = snap
                        .path
                        .as_ref()
                        .map_or("not found".to_owned(), |p| p.display().to_string());
                    ui.monospace(shown);
                    if snap.status == Status::Watching {
                        ui.weak("(watching)");
                    }
                    if ui.button("Change…").clicked() {
                        self.path_input =
                            Some(snap.path.as_ref().map(|p| p.display().to_string()).unwrap_or_default());
                    }
                }
                Some(input) => {
                    let edit = ui.add(
                        egui::TextEdit::singleline(input)
                            .hint_text("…/Path of Exile 2/logs/Client.txt")
                            .desired_width(360.0),
                    );
                    let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let mut choice = None;
                    if ui.button("Use").clicked() || enter {
                        let p = input.trim();
                        choice = Some((!p.is_empty()).then(|| PathBuf::from(p)));
                    }
                    if ui.button("Auto-detect").clicked() {
                        choice = Some(None);
                    }
                    if ui.button("Cancel").clicked() {
                        self.path_input = None;
                    }
                    if let Some(path) = choice {
                        self.path_input = None;
                        self.worker.send(Command::SetPath(path));
                    }
                }
            }
        });
    }

    fn undo_bar(&mut self, ui: &mut egui::Ui) {
        let Some((deleted, label)) = &self.last_deleted else { return };
        let mut undo = false;
        let mut dismiss = false;
        ui.horizontal(|ui| {
            ui.label(format!("Deleted {label}."));
            undo = ui.button("Undo").clicked();
            dismiss = ui.small_button("Dismiss").clicked();
        });
        if undo {
            self.worker.send(match deleted {
                Deleted::Session(id) => Command::DeleteSession(*id, false),
                Deleted::Run(key) => Command::DeleteRun(key.clone(), false),
            });
        }
        if undo || dismiss {
            self.last_deleted = None;
        }
    }

    fn session_picker(&mut self, ui: &mut egui::Ui, sessions: &[Session], current: &Session, now: i64) {
        ui.horizontal(|ui| {
            ui.label("Session:");
            egui::ComboBox::from_id_salt("session")
                .selected_text(session_label(current, now))
                .width(360.0)
                .show_ui(ui, |ui| {
                    for (i, s) in sessions.iter().enumerate().rev() {
                        let newest = i + 1 == sessions.len();
                        let picked = if newest { None } else { Some(s.id()) };
                        if ui.selectable_value(&mut self.selected, picked, session_label(s, now)).clicked() {
                            self.found_run = None;
                        }
                    }
                });
            if current.is_live(now) {
                let ok = crate::theme::success(ui.ctx());
                crate::theme::dot(ui, ok);
                ui.colored_label(ok, "live");
            }
            if ui
                .button("Delete session")
                .on_hover_text("Removes this session and its runs from history. You can undo it.")
                .clicked()
            {
                self.worker.send(Command::DeleteSession(current.id(), true));
                self.last_deleted = Some((
                    Deleted::Session(current.id()),
                    format!("the session from {}", fmt_local(current.started, "%b %e %H:%M")),
                ));
                self.selected = None;
            }
        });
    }

    fn summary(&self, ui: &mut egui::Ui, s: &Session, now: i64) {
        let maps: Vec<usize> = (0..s.runs.len()).filter(|&i| s.runs[i].kind == AreaKind::Map).collect();
        let deaths: u32 = s.runs.iter().map(|r| r.deaths).sum();
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("Session {}", fmt_duration(s.duration(now))));
            ui.label("·");
            ui.label(format!("In zones {}", fmt_duration(s.active_secs(now))));
            ui.label("·");
            ui.label(format!("Hideout/town {}", fmt_duration(s.paused_secs(now))));
            let afk = s.afk_secs(now);
            if afk > 0 {
                ui.label("·");
                ui.label(format!("AFK {}", fmt_duration(afk)));
            }
            ui.label("·");
            ui.label(format!("{} zones", s.runs.len()));
            if !maps.is_empty() {
                let total: i64 = maps.iter().map(|&i| s.run_secs(i, now)).sum();
                ui.label("·");
                ui.label(format!("{} maps, avg {}", maps.len(), fmt_duration(total / maps.len() as i64)));
            }
            if deaths > 0 {
                ui.label("·");
                ui.label(format!("{deaths} deaths"));
            }
        });

        let totals = self.loot_totals(s);
        let hours = s.duration(now) as f64 / 3600.0;
        ui.horizontal_wrapped(|ui| {
            if totals.is_empty() {
                ui.weak("Loot: type a value next to a run to total it here.");
                return;
            }
            let total: Vec<String> = totals.iter().map(|(c, a)| format!("{} {c}", fmt_amount(*a))).collect();
            ui.strong(format!("Loot: {}", total.join(" + ")));
            if hours >= 0.05 {
                let rate: Vec<String> = totals
                    .iter()
                    .map(|(c, a)| format!("{} {c}", fmt_amount(a / hours)))
                    .collect();
                ui.label(format!("({} per hour)", rate.join(" + ")));
            }
        });

        if s.is_live(now)
            && let Some(loc) = &s.location
        {
            let secs = (now - loc.since).max(0);
            if loc.afk {
                ui.weak(format!("AFK in {} for {}: the timer is paused.", loc.name, fmt_duration(secs)));
            } else if loc.kind.pauses() {
                ui.weak(format!("Now in {} for {}: the timer is paused.", loc.name, fmt_duration(secs)));
            } else if let Some(i) = loc.run {
                ui.label(format!(
                    "Now in {} ({}), {} so far.",
                    loc.name,
                    loc.kind.label(),
                    fmt_duration(s.run_secs(i, now))
                ));
            } else {
                ui.weak(format!("Now in {} (deleted run, not timed).", loc.name));
            }
        }
    }

    fn runs_table(&mut self, ui: &mut egui::Ui, session: &Session, now: i64) {
        if session.runs.is_empty() {
            ui.label("No maps or zones in this session (hideouts and towns aren't counted).");
            return;
        }
        let current = session
            .is_live(now)
            .then(|| session.location.as_ref().and_then(|l| l.run))
            .flatten();
        egui::Grid::new(("runs", session.id())).striped(true).num_columns(9).show(ui, |ui| {
            for h in ["Entered", "Area", "Type", "Level", "Time", "Deaths", "Loot", "Notes", ""] {
                ui.strong(h);
            }
            ui.end_row();
            // Newest first, so the run in progress is on top.
            for (i, run) in session.runs.iter().enumerate().rev() {
                let key = session.run_key(run);
                let time = fmt_local(run.first_entered, "%H:%M");
                if self.found_run.as_ref() == Some(&key) {
                    let marker = ui.label(egui::RichText::new(time).strong()
                        .background_color(ui.visuals().selection.bg_fill))
                        .on_hover_text("Opened from Find runs");
                    if self.scroll_to_found {
                        marker.scroll_to_me(Some(egui::Align::Center));
                    }
                } else {
                    ui.label(time);
                }
                if current == Some(i) {
                    ui.horizontal(|ui| {
                        let accent = ui.visuals().selection.stroke.color;
                        crate::theme::dot(ui, accent);
                        ui.strong(&run.name);
                    });
                } else {
                    ui.label(&run.name).on_hover_text(&run.area_id);
                }
                ui.label(run.kind.label());
                ui.label(run.area_level.to_string());
                let time = ui.label(fmt_duration(session.run_secs(i, now)));
                if run.visits > 1 {
                    time.on_hover_text(format!("{} visits", run.visits));
                }
                if run.deaths > 0 {
                    ui.label(run.deaths.to_string());
                } else {
                    ui.weak("–");
                }

                let mut loot = self.loot_of(&key, run).unwrap_or_default();
                let mut changed = false;
                ui.horizontal(|ui| {
                    changed |= ui
                        .add(
                            egui::DragValue::new(&mut loot.amount)
                                .range(0.0..=1e9)
                                .speed(0.1)
                                .max_decimals(2),
                        )
                        .changed();
                    egui::ComboBox::from_id_salt(("currency", session.id(), i))
                        .width(56.0)
                        .selected_text(loot.currency.short())
                        .show_ui(ui, |ui| {
                            for c in Currency::ALL {
                                changed |= ui.selectable_value(&mut loot.currency, c, c.short()).changed();
                            }
                        });
                });
                changed |= self.note_cell(ui, &key, &mut loot.note);
                if changed {
                    let loot = (!loot.is_empty()).then_some(loot);
                    self.pending.insert(key.clone(), loot.clone());
                    self.worker.send(Command::SetLoot(key.clone(), loot));
                }

                if ui.small_button("Delete").on_hover_text("Remove this run. You can undo it.").clicked() {
                    self.worker.send(Command::DeleteRun(key.clone(), true));
                    self.last_deleted = Some((Deleted::Run(key), run.name.clone()));
                }
                ui.end_row();
            }
        });
    }
}

impl RunsView {
    /// A one-line preview; click it to open a multi-line editor in place,
    /// which closes on Done, Escape or clicking elsewhere.
    fn note_cell(&mut self, ui: &mut egui::Ui, key: &RunKey, note: &mut String) -> bool {
        if self.editing_note.as_ref() != Some(key) {
            let first = note.lines().next().unwrap_or("").trim();
            let more = note.lines().count() > 1 || first.chars().count() > NOTE_PREVIEW_CHARS;
            let mut text: String = first.chars().take(NOTE_PREVIEW_CHARS).collect();
            if more {
                text.push('…');
            }
            let rich = if note.trim().is_empty() {
                egui::RichText::new("Add a note…").weak()
            } else {
                egui::RichText::new(text)
            };
            let resp = ui
                .add(egui::Button::new(rich).frame(false).min_size(egui::vec2(NOTE_WIDTH, 0.0)))
                .on_hover_cursor(egui::CursorIcon::Text);
            let resp = if note.trim().is_empty() { resp } else { resp.on_hover_text(note.as_str()) };
            if resp.clicked() {
                self.editing_note = Some(key.clone());
                self.focus_note = true;
            }
            return false;
        }
        let mut changed = false;
        ui.vertical(|ui| {
            let edit = ui.add(
                egui::TextEdit::multiline(note)
                    .hint_text("What dropped, what you crafted, what to remember…")
                    .desired_rows(5)
                    .desired_width(NOTE_WIDTH * 1.8),
            );
            if std::mem::take(&mut self.focus_note) {
                edit.request_focus();
            }
            changed = edit.changed();
            let done = ui.small_button("Done").clicked();
            let escape = edit.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape));
            // Clicking elsewhere closes it. Only close our own: a click on
            // another row's note may already have opened that one.
            if (done || escape || edit.lost_focus()) && self.editing_note.as_ref() == Some(key) {
                self.editing_note = None;
            }
        });
        changed
    }
}

impl MapView {
    fn ui(&mut self, ui: &mut egui::Ui, snap: &Snapshot, selected: i64, now: i64) {
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.session_only, false, "All sessions");
            ui.selectable_value(&mut self.session_only, true, "Selected session");
            ui.separator();
            ui.label("Rank by");
            ui.selectable_value(&mut self.ranking, Ranking::MostPlayed, "Runs");
            ui.selectable_value(&mut self.ranking, Ranking::Fastest, "Median time");
            ui.selectable_value(&mut self.ranking, Ranking::Loot, "Loot per hour");
            egui::ComboBox::new("map_currency", "Currency")
                .selected_text(self.currency.short())
                .width(65.0)
                .show_ui(ui, |ui| {
                    for c in Currency::ALL {
                        ui.selectable_value(&mut self.currency, c, c.short());
                    }
                });
        });
        let rows = if self.session_only {
            self.session.get(snap, Some(selected), now)
        } else {
            self.history.get(snap, None, now)
        };
        if rows.is_empty() {
            ui.weak("No timed maps in this selection. Leave a map to include it here.");
            return;
        }
        let currency = self.currency;
        let mut ranked: Vec<_> = rows.iter().collect();
        ranked.sort_by(|(_, a), (_, b)| match self.ranking {
            Ranking::MostPlayed => b.count.cmp(&a.count),
            Ranking::Fastest => a.median.cmp(&b.median),
            Ranking::Loot => b
                .rate(currency)
                .map_or(0.0, |r| r.1)
                .total_cmp(&a.rate(currency).map_or(0.0, |r| r.1)),
        });
        ui.weak("Excludes the live map. Loot per hour uses recorded amounts over all active map time. No currency conversion.");
        egui::ScrollArea::both()
            .id_salt("map_stats")
            .auto_shrink(false)
            .show(ui, |ui| {
                egui::Grid::new("map_stats_grid").striped(true).show(ui, |ui| {
                    for title in ["Map", "Level", "Runs", "Median", "Best", "Deaths", "Logged"] {
                        ui.strong(title);
                    }
                    ui.strong(format!("{}/h", currency.short()));
                    ui.end_row();
                    for ((id, level), stats) in ranked {
                        ui.label(&stats.name).on_hover_text(id);
                        ui.label(level.to_string());
                        ui.label(stats.count.to_string());
                        ui.monospace(fmt_duration(stats.median));
                        ui.monospace(fmt_duration(stats.best));
                        ui.label(stats.deaths.to_string());
                        let rate = stats.rate(currency);
                        ui.label(format!("{}/{}", rate.map_or(0, |r| r.0), stats.count))
                            .on_hover_text("Runs with loot entered in the selected currency");
                        if let Some((_, hourly)) = rate {
                            ui.strong(fmt_amount(hourly));
                        } else {
                            ui.weak("–");
                        }
                        ui.end_row();
                    }
                });
            });
    }
}

const NOTE_WIDTH: f32 = 200.0;
const NOTE_PREVIEW_CHARS: usize = 32;

fn stored_loot(sessions: &[Session], key: &RunKey) -> Option<Option<Loot>> {
    let s = sessions.iter().find(|s| s.id() == key.session)?;
    let r = s.runs.iter().find(|r| r.area_id == key.area_id && r.seed == key.seed)?;
    Some(r.loot.clone())
}

fn session_label(s: &Session, now: i64) -> String {
    let who = s
        .character
        .as_ref()
        .map_or("unknown character".to_owned(), |c| format!("{} ({} {})", c.name, c.class, c.level));
    format!(
        "{} · {who} · {} · {} zones",
        fmt_local(s.started, "%a %b %e %H:%M"),
        fmt_duration(s.duration(now)),
        s.runs.len()
    )
}

fn fmt_local(ts: i64, fmt: &str) -> String {
    Local
        .timestamp_opt(ts, 0)
        .single()
        .map(|d| d.format(fmt).to_string())
        .unwrap_or_default()
}

/// `4:05`, `1:02:03`
fn fmt_duration(secs: i64) -> String {
    let secs = secs.max(0);
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn fmt_amount(a: f64) -> String {
    let s = format!("{a:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(fmt_duration(65), "1:05");
        assert_eq!(fmt_duration(3723), "1:02:03");
        assert_eq!(fmt_duration(-5), "0:00");
        assert_eq!(fmt_amount(3.0), "3");
        assert_eq!(fmt_amount(2.5), "2.5");
        assert_eq!(fmt_amount(1.333), "1.33");
    }
}
