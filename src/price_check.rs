//! Price check panel: item text in (clipboard or paste), trade listings out.

mod recent;
mod summary;

use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};

use eframe::egui;

use crate::item::{self, Item};
use crate::repaint::Repaints;
use crate::trade::data::TradeData;
use crate::trade::query::{DEFAULT_TOLERANCE, Mode, Search};
use crate::trade::{Listing, TradeClient, TradeError};

type Shared<T> = Arc<Mutex<Option<T>>>;

/// Trade "status" options, (id, label).
const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("securable", "Instant buyout"),
    ("available", "Instant buyout and in person"),
    ("online", "In person (online)"),
    ("any", "Any"),
];

#[derive(Clone)]
struct Results {
    cached: bool,
    checked: u64,
    samples: Vec<summary::Sample>,
    league: String,
    search_id: String,
    total: u64,
    listings: Vec<Listing>,
}

impl Results {
    fn summary_ui(&self, ui: &mut egui::Ui, data: &TradeData) {
        if self.cached {
            ui.colored_label(ui.visuals().warn_fg_color, "Search rate limited. Showing saved listings.");
        }
        let age = crate::auth::now_unix().saturating_sub(self.checked);
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(60 - age % 60));
        let count = self.listings.len();
        let noun = if count == 1 { "listing" } else { "listings" };
        ui.weak(format!("Checked {} · {count} {noun} sampled", ago(age)));
        if self.samples.is_empty() { return; }
        egui::Frame::group(ui.style()).inner_margin(10).show(ui, |ui| {
            for sample in &self.samples {
                let mut label = data.currency_name(&sample.currency).to_string();
                if sample.stack > 1 {
                    label.push_str(&format!(" ×{}", sample.stack));
                }
                ui.horizontal_wrapped(|ui| {
                    ui.strong(label);
                    if sample.count == 1 {
                        ui.label(format!("{} · single listing", fmt_amount(sample.low)));
                    } else {
                        ui.label(format!("Low {}", fmt_amount(sample.low)));
                        ui.strong(format!("Median {}", fmt_amount(sample.median)));
                        ui.weak(format!("({})", sample.count));
                    }
                });
            }
        }).response.on_hover_text("Asking prices from the fetched listings only, grouped by currency and stack size.");
    }
}

enum Completion {
    Copied(Result<String, String>, bool),
    Searched(Result<Results, TradeError>),
}

/// Keep the form busy until the UI consumes the reply, including the gap
/// between a worker finishing and the following repaint.
struct Pending {
    label: &'static str,
    reply: Receiver<Completion>,
}

impl Pending {
    fn start(
        repaint: Repaints,
        label: &'static str,
        work: impl FnOnce() -> Completion + Send + 'static,
    ) -> Self {
        let (tx, reply) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(work());
            repaint.completion();
        });
        Self { label, reply }
    }
}

pub struct PriceCheck {
    client: Arc<TradeClient>,
    data: Shared<Result<Arc<TradeData>, String>>,
    league: String,
    status: &'static str,
    input: String,
    item: Option<Item>,
    search: Option<Search>,
    message: Option<String>,
    results: Option<Result<Results, String>>,
    recent: VecDeque<recent::Check>,
    pending: Option<Pending>,
    /// Set when the panel should close; taken by `take_close`.
    close: bool,
    pub(crate) repaint: Repaints,
}

impl PriceCheck {
    pub fn new(ctx: egui::Context, contact: Option<&str>) -> Result<Self, String> {
        let repaint = Repaints::new(ctx);
        let client = Arc::new(TradeClient::new(contact).map_err(|e| e.to_string())?);
        let data: Shared<Result<Arc<TradeData>, String>> = Arc::new(Mutex::new(None));
        {
            let (client, data, repaint) = (client.clone(), data.clone(), repaint.clone());
            std::thread::spawn(move || {
                let cache = directories::ProjectDirs::from("", "", "hoodedlay")
                    .map(|d| d.cache_dir().join("trade"));
                let loaded = TradeData::load(&client, cache.as_deref())
                    .map(Arc::new)
                    .map_err(|e| format!("couldn't load trade data: {e}"));
                *data.lock().unwrap() = Some(loaded);
                repaint.notify();
            });
        }
        Ok(Self::with_data(repaint, client, data))
    }

    fn with_data(
        repaint: Repaints,
        client: Arc<TradeClient>,
        data: Shared<Result<Arc<TradeData>, String>>,
    ) -> Self {
        Self {
            client,
            data,
            league: String::new(),
            status: STATUS_OPTIONS[0].0,
            input: String::new(),
            item: None,
            search: None,
            message: None,
            results: None,
            recent: VecDeque::new(),
            pending: None,
            close: false,
            repaint,
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let data = match &*self.data.lock().unwrap() {
            None => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Loading trade data…");
                });
                return;
            }
            Some(Err(e)) => {
                ui.colored_label(ui.visuals().error_fg_color, e);
                return;
            }
            Some(Ok(d)) => d.clone(),
        };
        self.ensure_league(&data);

        ui.add_enabled_ui(self.pending.is_none(), |ui| self.toolbar(ui, &data));
        if let Some(job) = &self.pending {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(job.label);
            });
        }
        if let Some(msg) = &self.message {
            ui.colored_label(ui.visuals().warn_fg_color, msg);
        }
        egui::CollapsingHeader::new("Item text")
            .default_open(self.item.is_none())
            .show(ui, |ui| {
                if self.pending.is_some() {
                    ui.disable();
                }
                if ui
                    .add(
                        egui::TextEdit::multiline(&mut self.input)
                            .hint_text("Copy an item in game with Ctrl+C, or paste its text here")
                            .desired_rows(6)
                            .desired_width(f32::INFINITY)
                            .font(egui::TextStyle::Monospace),
                    )
                    .changed()
                {
                    self.reset_parsed();
                }
                if ui.button("Parse").clicked() {
                    self.parse_input(&data, false);
                }
            });
        ui.separator();
        egui::ScrollArea::vertical().show(ui, |ui| {
            self.filters_ui(ui, &data);
            self.results_ui(ui, &data);
        });
    }

    fn ensure_league(&mut self, data: &TradeData) {
        if self.league.is_empty() {
            self.league = data.default_league().unwrap_or_default().to_owned();
        }
    }

    fn loaded_data(&self) -> Option<Arc<TradeData>> {
        self.data
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|d| d.as_ref().ok())
            .cloned()
    }

    /// The overlay hotkey: one clipboard read and at most one search, like
    /// the Check clipboard button. Ignored while a search is running.
    ///
    /// `send_copy` sends the game one Ctrl+C, so the hovered item lands on
    /// the clipboard; the item is then parsed and searched once. Ignored
    /// while a copy or search is running.
    ///
    /// `close_if_same`: the overlay panel is open. If the copied item is the
    /// one already shown, nothing is searched and `take_close` returns true.
    pub fn hotkey_check(&mut self, send_copy: fn() -> Result<(), String>, close_if_same: bool) {
        if self.pending.is_some() {
            return;
        }
        if self.loaded_data().is_none() {
            self.repaint.notify();
            self.message = Some("Trade data is still loading. Try again in a moment.".into());
            return;
        }
        self.start_copy(close_if_same, move || copy_item(send_copy));
    }

    fn start_copy(
        &mut self,
        close_if_same: bool,
        read: impl FnOnce() -> Result<String, String> + Send + 'static,
    ) {
        if self.pending.is_some() {
            return;
        }
        self.message = None;
        self.repaint.notify();
        self.pending = Some(Pending::start(
            self.repaint.clone(),
            "Reading clipboard…",
            move || Completion::Copied(read(), close_if_same),
        ));
    }

    /// The companion and overlay may both poll during a frame. Each reply
    /// is consumed once and only a successful copy can launch a search.
    pub fn update(&mut self) {
        let Some(job) = &self.pending else { return };
        let reply = job.reply.try_recv();
        if matches!(reply, Err(TryRecvError::Empty)) {
            return;
        }
        self.pending = None;
        match reply {
            Ok(Completion::Searched(result)) => {
                self.results = Some(match result {
                    Ok(r) => {
                        self.remember(&r);
                        Ok(r)
                    }
                    Err(e @ TradeError::RateLimited(_)) => self.cached_results().ok_or_else(|| e.to_string()),
                    Err(e) => Err(e.to_string()),
                });
            }
            Ok(Completion::Copied(Ok(text), true)) if self.item.is_some() && text == self.input => {
                self.close = true;
            }
            Ok(Completion::Copied(Ok(text), _)) => {
                let Some(data) = self.loaded_data() else { return };
                self.ensure_league(&data);
                self.input = text;
                self.parse_input(&data, true);
                self.explain_non_item();
            }
            Ok(Completion::Copied(Err(e), _)) => self.message = Some(e),
            Err(_) => self.message = Some("Price check stopped unexpectedly. Try again.".into()),
        }
    }

    /// Whether the overlay panel should close: the hotkey was pressed again
    /// on the item it already shows.
    pub fn take_close(&mut self) -> bool {
        std::mem::take(&mut self.close)
    }

    /// A clearer message than the parser's when the clipboard isn't an item.
    fn explain_non_item(&mut self) {
        if self.item.is_none() && !self.input.contains("Rarity:") {
            self.message =
                Some("That isn't item text. Copy an item in game with Ctrl+C and try again.".into());
        }
    }

    /// The compact panel for the overlay. Uses the league and listing
    /// status picked in the app.
    pub fn overlay_ui(&mut self, ui: &mut egui::Ui, hotkey: &str) {
        let data = match &*self.data.lock().unwrap() {
            None => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Loading trade data…");
                });
                return;
            }
            Some(Err(e)) => {
                ui.colored_label(ui.visuals().error_fg_color, e);
                return;
            }
            Some(Ok(d)) => d.clone(),
        };
        let busy = self.pending.is_some();
        if let Some(job) = &self.pending {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(job.label);
            });
        }
        if let Some(msg) = &self.message {
            ui.colored_label(ui.visuals().warn_fg_color, msg);
        }
        if let Some(title) = self.title() {
            ui.label(egui::RichText::new(title).strong());
            egui::CollapsingHeader::new("Filters")
                .id_salt("overlay-filters")
                .show(ui, |ui| {
                    egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                        self.filter_controls(ui);
                    });
                    if ui
                        .add_enabled(!busy, egui::Button::new("Search again"))
                        .on_hover_text("One search with these filters")
                        .clicked()
                    {
                        self.run_search();
                    }
                });
        } else if !busy && self.message.is_none() {
            let key = if hotkey.trim().is_empty() {
                "the price check hotkey"
            } else {
                hotkey
            };
            ui.weak(format!("In game, hover an item and press {key}."));
        }
        self.results_compact(ui, &data);
    }

    fn results_compact(&self, ui: &mut egui::Ui, data: &TradeData) {
        let Some(results) = &self.results else { return };
        let r = match results {
            Ok(r) => r,
            Err(e) => {
                ui.colored_label(ui.visuals().error_fg_color, e);
                return;
            }
        };
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(format!("{} listed in {}", r.total, r.league));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.link("Trade site").clicked() {
                    let _ = webbrowser::open(&TradeClient::web_url(&r.league, &r.search_id));
                }
            });
        });
        r.summary_ui(ui, data);
        if r.listings.is_empty() {
            ui.weak("No listings match. Untick some filters and search again.");
            return;
        }
        let now = crate::auth::now_unix();
        egui::Grid::new("overlay-listings")
            .striped(true)
            .num_columns(3)
            .show(ui, |ui| {
                for l in &r.listings {
                    let mut price = match &l.listing.price {
                        Some(p) => format!("{} {}", fmt_amount(p.amount), data.currency_name(&p.currency)),
                        None => "no price".to_owned(),
                    };
                    if let Some(s) = l.item.stack_size.filter(|&s| s > 1) {
                        price.push_str(&format!(" for {s}"));
                    }
                    ui.strong(price);
                    ui.label(
                        l.listing
                            .indexed
                            .as_deref()
                            .and_then(parse_iso_utc)
                            .map(|t| ago(now.saturating_sub(t)))
                            .unwrap_or_default(),
                    );
                    ui.weak(
                        l.listing
                            .account
                            .as_ref()
                            .map_or(String::new(), |a| a.status().to_string()),
                    );
                    ui.end_row();
                }
            });
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, data: &TradeData) {
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("league")
                .selected_text(&self.league)
                .show_ui(ui, |ui| {
                    for l in &data.leagues {
                        if ui.selectable_value(&mut self.league, l.clone(), l).changed() {
                            self.repaint.notify();
                            self.results = None;
                        }
                    }
                });
            let status_label = STATUS_OPTIONS
                .iter()
                .find(|(id, _)| *id == self.status)
                .map_or("", |(_, l)| *l);
            egui::ComboBox::from_id_salt("status")
                .selected_text(status_label)
                .show_ui(ui, |ui| {
                    for (id, label) in STATUS_OPTIONS {
                        if ui.selectable_value(&mut self.status, *id, *label).changed() {
                            self.repaint.notify();
                            self.results = None;
                        }
                    }
                });
            if ui
                .button("Check clipboard")
                .on_hover_text("Reads the item you copied in game with Ctrl+C and searches")
                .clicked()
            {
                self.start_copy(false, || {
                    arboard::Clipboard::new()
                        .and_then(|mut c| c.get_text())
                        .map_err(|e| format!("couldn't read the clipboard: {e}"))
                });
            }
            if ui
                .add_enabled(self.search.is_some(), egui::Button::new("Search"))
                .clicked()
            {
                self.run_search();
            }
            self.recent_ui(ui);
            let has_anything = !self.input.is_empty()
                || self.item.is_some()
                || self.message.is_some()
                || self.results.is_some();
            if ui
                .add_enabled(has_anything, egui::Button::new("Clear"))
                .on_hover_text("Clears the item text, filters and results")
                .clicked()
            {
                self.clear();
            }
        });
    }

    /// Back to an empty form. Disabled while a search runs, so a late
    /// result can't land on the cleared form.
    fn clear(&mut self) {
        self.input.clear();
        self.reset_parsed();
    }

    fn reset_parsed(&mut self) {
        self.item = None;
        self.search = None;
        self.message = None;
        self.repaint.notify();
        self.results = None;
    }

    fn parse_input(&mut self, data: &TradeData, then_search: bool) {
        self.repaint.notify();
        self.results = None;
        match item::parse(&self.input) {
            Ok(item) => {
                let search = Search::from_item(&item, data, DEFAULT_TOLERANCE);
                self.message = search
                    .base
                    .is_none()
                    .then(|| "Couldn't tell the base type; results may be broad.".to_owned());
                self.item = Some(item);
                self.search = Some(search);
                if then_search {
                    self.run_search();
                }
            }
            Err(e) => {
                self.item = None;
                self.search = None;
                self.message = Some(e.to_string());
            }
        }
    }

    fn run_search(&mut self) {
        let Some(search) = &self.search else { return };
        if self.pending.is_some() {
            return;
        }
        let query = search.to_json(self.status);
        let league = self.league.clone();
        self.repaint.notify();
        self.results = None;
        let client = self.client.clone();
        self.pending = Some(Pending::start(self.repaint.clone(), "Searching…", move || {
            let result = client
                .search(&league, &query)
                .and_then(|found| {
                    let listings = client.fetch(&found)?;
                    Ok(Results {
                        cached: false,
                        checked: crate::auth::now_unix(),
                        samples: summary::summarize(&listings),
                        league,
                        search_id: found.id,
                        total: found.total,
                        listings,
                    })
                });
            Completion::Searched(result)
        }));
    }

    /// The item's name and base, once one is parsed.
    fn title(&self) -> Option<String> {
        let (item, search) = (self.item.as_ref()?, self.search.as_ref()?);
        Some(match (&item.name, &search.base) {
            (Some(n), Some(b)) => format!("{n}, {b}"),
            (None, Some(b)) => b.clone(),
            (Some(n), None) => n.clone(),
            (None, None) => item.type_line.clone(),
        })
    }

    fn filters_ui(&mut self, ui: &mut egui::Ui, data: &TradeData) {
        let Some(title) = self.title() else { return };
        ui.heading(title);
        if let Some(Ok(r)) = &self.results {
            r.summary_ui(ui, data);
        }
        self.filter_controls(ui);
        ui.separator();
    }

    fn filter_controls(&mut self, ui: &mut egui::Ui) {
        ui.add_enabled_ui(self.pending.is_none(), |ui| self.edit_filters(ui));
    }

    fn edit_filters(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        let Some(search) = &mut self.search else {
            return;
        };
        ui.horizontal(|ui| {
            if let Some(t) = &mut search.item_level {
                changed |= ui.checkbox(&mut t.enabled, "Item level ≥").changed();
                changed |= ui
                    .add(egui::DragValue::new(&mut t.value).range(1..=100))
                    .changed();
            }
            if let Some(t) = &mut search.gem_level {
                changed |= ui.checkbox(&mut t.enabled, "Gem level ≥").changed();
                changed |= ui.add(egui::DragValue::new(&mut t.value).range(1..=40)).changed();
            }
            if let Some(c) = &mut search.corrupted {
                changed |= ui.checkbox(c, "Corrupted").changed();
            }
        });

        if !search.totals.is_empty() {
            ui.label("Totals")
                .on_hover_text("Summed over all the item's mods, like the trade site's pseudo stats. Items with different mods but the same totals match.");
            egui::Grid::new("total_filters").striped(true).show(ui, |ui| {
                for f in &mut search.totals {
                    changed |= ui.checkbox(&mut f.enabled, &f.text).changed();
                    changed |= bound(ui, "min", &mut f.min);
                    changed |= bound(ui, "max", &mut f.max);
                    ui.end_row();
                }
            });
            ui.label("Mods");
        }
        egui::Grid::new("stat_filters").striped(true).show(ui, |ui| {
            for f in &mut search.stats {
                let label = if f.kind.label().is_empty() {
                    f.text.clone()
                } else {
                    format!("{} ({})", f.text, f.kind.label())
                };
                changed |= ui.checkbox(&mut f.enabled, label).changed();
                changed |= bound(ui, "min", &mut f.min);
                changed |= bound(ui, "max", &mut f.max);
                let similar = f.mode == Mode::Similar;
                let mode = ui
                    .add_enabled(f.enabled, egui::Button::new(if similar { "similar" } else { "required" }).small())
                    .on_hover_text("Required: every listing has this mod. Similar: listings need only some of the similar mods.");
                if mode.clicked() {
                    f.mode = if similar { Mode::Required } else { Mode::Similar };
                    changed = true;
                }
                ui.end_row();
            }
        });
        let similar = search.stats.iter().filter(|f| f.enabled && f.mode == Mode::Similar).count() as u32;
        if similar > 0 {
            ui.horizontal(|ui| {
                ui.label("Match at least");
                changed |= ui.add(egui::DragValue::new(&mut search.similar_min).range(1..=similar)).changed();
                ui.label(format!("of the {similar} similar mods"));
            });
        }
        if changed {
            self.repaint.notify();
            self.results = None;
        }
        for line in &search.unmatched {
            ui.weak(format!("not searchable: {line}"));
        }
    }

    fn results_ui(&self, ui: &mut egui::Ui, data: &TradeData) {
        let Some(results) = &self.results else { return };
        let r = match results {
            Ok(r) => r,
            Err(e) => {
                ui.colored_label(ui.visuals().error_fg_color, e);
                return;
            }
        };
        ui.horizontal(|ui| {
            ui.label(format!("{} listed", r.total));
            if ui.link("Open on trade site").clicked() {
                let _ = webbrowser::open(&TradeClient::web_url(&r.league, &r.search_id));
            }
        });
        if r.listings.is_empty() {
            ui.label("No listings match. Untick some filters or lower the minimums.");
            return;
        }
        let now = crate::auth::now_unix();
        egui::Grid::new("listings").striped(true).show(ui, |ui| {
            ui.strong("Price");
            ui.strong("Item");
            ui.strong("Listed");
            ui.strong("Seller");
            ui.end_row();
            for l in &r.listings {
                match &l.listing.price {
                    Some(p) => ui.label(format!(
                        "{} {}",
                        fmt_amount(p.amount),
                        data.currency_name(&p.currency)
                    )),
                    None => ui.weak("no price"),
                };
                let mut item = if l.item.name.is_empty() {
                    l.item.type_line.clone()
                } else {
                    format!("{} {}", l.item.name, l.item.type_line)
                };
                if let Some(s) = l.item.stack_size.filter(|&s| s > 1) {
                    item.push_str(&format!(" ×{s}"));
                }
                if let Some(ilvl) = l.item.ilvl {
                    item.push_str(&format!(" (ilvl {ilvl})"));
                }
                if l.item.corrupted {
                    item.push_str(", corrupted");
                }
                ui.label(item);
                ui.label(
                    l.listing
                        .indexed
                        .as_deref()
                        .and_then(parse_iso_utc)
                        .map(|t| ago(now.saturating_sub(t)))
                        .unwrap_or_default(),
                );
                let seller = l
                    .listing
                    .account
                    .as_ref()
                    .map_or(String::new(), |a| format!("{} ({})", a.name, a.status()));
                ui.label(seller);
                ui.end_row();
            }
        });
    }
}

/// Sends the copy keystroke and waits for the game to put the item on the
/// clipboard. Off the UI thread.
fn copy_item(send_copy: fn() -> Result<(), String>) -> Result<String, String> {
    const WAIT: std::time::Duration = std::time::Duration::from_millis(1000);
    const STEP: std::time::Duration = std::time::Duration::from_millis(30);
    let mut clipboard =
        arboard::Clipboard::new().map_err(|e| format!("couldn't read the clipboard: {e}"))?;
    let before = clipboard.get_text().ok();
    send_copy().map_err(|e| format!("couldn't copy the item: {e}"))?;
    let start = std::time::Instant::now();
    let mut text = before.clone();
    while start.elapsed() < WAIT {
        std::thread::sleep(STEP);
        text = clipboard.get_text().ok();
        if text.is_some() && text != before {
            break;
        }
    }
    match text {
        // Changed, or the same item copied again.
        Some(t) if Some(&t) != before.as_ref() || t.contains("Rarity:") => Ok(t),
        _ => Err("Nothing was copied. Hover an item in game, then press the hotkey.".into()),
    }
}

fn bound(ui: &mut egui::Ui, label: &str, v: &mut Option<f64>) -> bool {
    match v {
        Some(x) => ui
            .add(egui::DragValue::new(x).prefix(format!("{label} ")).speed(0.5))
            .changed(),
        None => {
            ui.label("");
            false
        }
    }
}

fn fmt_amount(a: f64) -> String {
    if a > 0.0 && a < 0.01 {
        "<0.01".into()
    } else if a.fract() == 0.0 {
        format!("{a:.0}")
    } else {
        format!("{a:.2}").trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

fn ago(secs: u64) -> String {
    match secs {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", secs / 60),
        3600..86400 => format!("{} h ago", secs / 3600),
        _ => format!("{} d ago", secs / 86400),
    }
}

/// `2026-12-26T20:15:39Z` → Unix seconds.
fn parse_iso_utc(s: &str) -> Option<u64> {
    let s = s.strip_suffix('Z')?;
    let (date, time) = s.split_once('T')?;
    let mut d = date.split('-').map(|p| p.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let mut t = time.split(':').map(|p| p.parse::<i64>().ok());
    let (h, min, sec) = (t.next()??, t.next()??, t.next()??);
    // Days from civil date (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days * 86_400 + h * 3600 + min * 60 + sec).ok()
}

#[cfg(test)]
impl PriceCheck {
    /// A panel showing `text` parsed against `data`, with no search run.
    pub(crate) fn parsed_for_test(data: TradeData, text: &str) -> Self {
        let data = Arc::new(data);
        let mut panel = Self::with_data(
            Repaints::new(egui::Context::default()),
            Arc::new(TradeClient::new(None).unwrap()),
            Arc::new(Mutex::new(Some(Ok(data.clone())))),
        );
        panel.input = text.to_owned();
        panel.parse_input(&data, false);
        panel
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panel() -> PriceCheck {
        PriceCheck::with_data(
            Repaints::new(egui::Context::default()),
            Arc::new(TradeClient::new(None).unwrap()),
            Arc::new(Mutex::new(Some(Ok(Arc::new(TradeData::default()))))),
        )
    }

    #[test]
    fn clipboard_job_runs_off_thread_and_blocks_overlapping_actions() {
        let mut panel = panel();
        let caller = std::thread::current().id();
        let (tx, rx) = mpsc::channel();
        panel.start_copy(false, move || {
            tx.send(std::thread::current().id()).unwrap();
            Err("clipboard unavailable".into())
        });
        assert_ne!(
            caller,
            rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap()
        );
        panel.start_copy(false, || Err("unexpected second copy".into()));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while panel.pending.is_some() {
            panel.update();
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert_eq!(panel.message.as_deref(), Some("clipboard unavailable"));
    }

    #[test]
    fn same_item_closes_once_and_editing_invalidates_listings() {
        let mut panel = panel();
        panel.input = "Item Class: Currency\nRarity: Currency\nExalted Orb\n--------".into();
        panel.parse_input(&TradeData::default(), false);
        assert!(panel.item.is_some());
        let (tx, reply) = mpsc::channel();
        panel.pending = Some(Pending { label: "Copy", reply });
        tx.send(Completion::Copied(Ok(panel.input.clone()), true))
            .unwrap();
        panel.update();
        assert!(panel.take_close());
        panel.update();
        assert!(!panel.take_close());
        assert!(panel.pending.is_none());
        panel.results = Some(Err("previous result".into()));
        panel.input.push('!');
        panel.reset_parsed();
        assert!(panel.input.ends_with('!'));
        assert!(panel.search.is_none() && panel.item.is_none() && panel.results.is_none());
    }

    #[test]
    fn recent_checks_restore_exact_filters_without_a_request() {
        let mut panel = panel();
        panel.input = "Item Class: Currency\nRarity: Currency\nExalted Orb\n--------".into();
        panel.parse_input(&TradeData::default(), false);
        panel.status = "online";
        let filters = panel.search.clone().unwrap();
        for n in 0..15 {
            let r = Results { cached: false, checked: n, league: format!("League {n}"), total: n,
                search_id: n.to_string(), listings: vec![], samples: vec![] };
            panel.remember(&r);
            panel.remember(&r);
        }
        assert_eq!(panel.recent.len(), 12);
        panel.clear();
        panel.status = "any";
        use egui_kittest::kittest::Queryable;
        let mut harness = egui_kittest::Harness::builder()
            .with_size([420.0, 480.0])
            .build_ui(|ui| panel.recent_ui(ui));
        harness.run();
        harness.get_by_label("Recent (12)").click();
        harness.run();
        harness.get_by_label_contains("League 13").click();
        harness.run();
        drop(harness);
        assert_eq!(panel.search, Some(filters));
        assert_eq!(panel.league, "League 13");
        assert_eq!(panel.status, "online");
        assert_eq!(panel.results.as_ref().unwrap().as_ref().unwrap().checked, 13);
        assert!(panel.pending.is_none());

        // A blocked refresh can display exactly this snapshot without
        // changing its age or recording another successful search.
        let (tx, reply) = mpsc::channel();
        panel.pending = Some(Pending { label: "Searching", reply });
        tx.send(Completion::Searched(Err(TradeError::RateLimited(
            std::time::Duration::from_secs(2),
        )))).unwrap();
        panel.update();
        let saved = panel.results.as_ref().unwrap().as_ref().unwrap();
        assert!(saved.cached);
        assert_eq!(saved.checked, 13);
        assert_eq!(panel.recent.len(), 12);
        panel.status = "any";
        assert!(panel.cached_results().is_none());
        panel.status = "online";
        panel.league = "Different league".into();
        assert!(panel.cached_results().is_none());
    }

    #[test]
    fn iso_dates() {
        assert_eq!(parse_iso_utc("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_iso_utc("2026-12-26T20:15:39Z"), Some(1_798_316_139));
        assert_eq!(parse_iso_utc("garbage"), None);
    }

    #[test]
    fn amounts() {
        assert_eq!(fmt_amount(3.0), "3");
        assert_eq!(fmt_amount(0.5), "0.5");
        assert_eq!(fmt_amount(0.001), "<0.01");
        assert_eq!(fmt_amount(2.999), "3");
    }
}
