//! Price check panel: item text in (clipboard or paste), trade listings out.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use eframe::egui;

use crate::item::{self, Item};
use crate::trade::data::TradeData;
use crate::trade::query::{DEFAULT_TOLERANCE, Search};
use crate::trade::{Listing, TradeClient};

type Shared<T> = Arc<Mutex<Option<T>>>;

/// Trade "status" options, (id, label).
const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("securable", "Instant buyout"),
    ("available", "Instant buyout and in person"),
    ("online", "In person (online)"),
    ("any", "Any"),
];

struct Results {
    league: String,
    search_id: String,
    total: u64,
    listings: Vec<Listing>,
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
    results: Shared<Result<Results, String>>,
    busy: Arc<AtomicBool>,
    ctx: egui::Context,
}

impl PriceCheck {
    pub fn new(ctx: egui::Context, contact: Option<&str>) -> Result<Self, String> {
        let client = Arc::new(TradeClient::new(contact).map_err(|e| e.to_string())?);
        let data: Shared<Result<Arc<TradeData>, String>> = Arc::new(Mutex::new(None));
        {
            let (client, data, ctx) = (client.clone(), data.clone(), ctx.clone());
            std::thread::spawn(move || {
                let cache = directories::ProjectDirs::from("", "", "hoodedlay")
                    .map(|d| d.cache_dir().join("trade"));
                let loaded = TradeData::load(&client, cache.as_deref())
                    .map(Arc::new)
                    .map_err(|e| format!("couldn't load trade data: {e}"));
                *data.lock().unwrap() = Some(loaded);
                ctx.request_repaint();
            });
        }
        Ok(Self {
            client,
            data,
            league: String::new(),
            status: STATUS_OPTIONS[0].0,
            input: String::new(),
            item: None,
            search: None,
            message: None,
            results: Arc::new(Mutex::new(None)),
            busy: Arc::new(AtomicBool::new(false)),
            ctx,
        })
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
        if self.league.is_empty() {
            self.league = data.default_league().unwrap_or_default().to_owned();
        }

        self.toolbar(ui, &data);
        if let Some(msg) = &self.message {
            ui.colored_label(ui.visuals().warn_fg_color, msg);
        }
        egui::CollapsingHeader::new("Item text")
            .default_open(self.item.is_none())
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut self.input)
                        .hint_text("Copy an item in game with Ctrl+C, or paste its text here")
                        .desired_rows(6)
                        .desired_width(f32::INFINITY)
                        .font(egui::TextStyle::Monospace),
                );
                if ui.button("Parse").clicked() {
                    self.parse_input(&data, false);
                }
            });
        ui.separator();
        egui::ScrollArea::vertical().show(ui, |ui| {
            self.filters_ui(ui);
            self.results_ui(ui, &data);
        });
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, data: &TradeData) {
        let busy = self.busy.load(Ordering::Relaxed);
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("league")
                .selected_text(&self.league)
                .show_ui(ui, |ui| {
                    for l in &data.leagues {
                        ui.selectable_value(&mut self.league, l.clone(), l);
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
                        ui.selectable_value(&mut self.status, *id, *label);
                    }
                });
            if ui
                .add_enabled(!busy, egui::Button::new("Check clipboard"))
                .on_hover_text("Reads the item you copied in game with Ctrl+C and searches")
                .clicked()
            {
                self.check_clipboard(data);
            }
            if ui
                .add_enabled(!busy && self.search.is_some(), egui::Button::new("Search"))
                .clicked()
            {
                self.run_search();
            }
            let has_anything = !self.input.is_empty()
                || self.item.is_some()
                || self.message.is_some()
                || self.results.lock().unwrap().is_some();
            if ui
                .add_enabled(!busy && has_anything, egui::Button::new("Clear"))
                .on_hover_text("Clears the item text, filters and results")
                .clicked()
            {
                self.clear();
            }
            if busy {
                ui.spinner();
            }
        });
    }

    /// Back to an empty form. Disabled while a search runs, so a late
    /// result can't land on the cleared form.
    fn clear(&mut self) {
        self.input.clear();
        self.item = None;
        self.search = None;
        self.message = None;
        *self.results.lock().unwrap() = None;
    }

    /// One clipboard read and at most one search per click (GGG's rule:
    /// one action per user input).
    fn check_clipboard(&mut self, data: &TradeData) {
        match arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
            Ok(text) => {
                self.input = text;
                self.parse_input(data, true);
            }
            Err(e) => self.message = Some(format!("couldn't read the clipboard: {e}")),
        }
    }

    fn parse_input(&mut self, data: &TradeData, then_search: bool) {
        *self.results.lock().unwrap() = None;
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
        if self.busy.swap(true, Ordering::SeqCst) {
            return;
        }
        let query = search.to_json(self.status);
        let league = self.league.clone();
        let (client, slot, busy, ctx) = (
            self.client.clone(),
            self.results.clone(),
            self.busy.clone(),
            self.ctx.clone(),
        );
        std::thread::spawn(move || {
            let result = client
                .search(&league, &query)
                .and_then(|found| {
                    let listings = client.fetch(&found)?;
                    Ok(Results {
                        league,
                        search_id: found.id,
                        total: found.total,
                        listings,
                    })
                })
                .map_err(|e| e.to_string());
            *slot.lock().unwrap() = Some(result);
            busy.store(false, Ordering::SeqCst);
            ctx.request_repaint();
        });
    }

    fn filters_ui(&mut self, ui: &mut egui::Ui) {
        let (Some(item), Some(search)) = (&self.item, &mut self.search) else {
            return;
        };
        let title = match (&item.name, &search.base) {
            (Some(n), Some(b)) => format!("{n}, {b}"),
            (None, Some(b)) => b.clone(),
            (Some(n), None) => n.clone(),
            (None, None) => item.type_line.clone(),
        };
        ui.heading(title);

        ui.horizontal(|ui| {
            if let Some(t) = &mut search.item_level {
                ui.checkbox(&mut t.enabled, "Item level ≥");
                ui.add(egui::DragValue::new(&mut t.value).range(1..=100));
            }
            if let Some(t) = &mut search.gem_level {
                ui.checkbox(&mut t.enabled, "Gem level ≥");
                ui.add(egui::DragValue::new(&mut t.value).range(1..=40));
            }
            if let Some(c) = &mut search.corrupted {
                ui.checkbox(c, "Corrupted");
            }
        });

        egui::Grid::new("stat_filters").striped(true).show(ui, |ui| {
            for f in &mut search.stats {
                let label = if f.kind.label().is_empty() {
                    f.text.clone()
                } else {
                    format!("{} ({})", f.text, f.kind.label())
                };
                ui.checkbox(&mut f.enabled, label);
                bound(ui, "min", &mut f.min);
                bound(ui, "max", &mut f.max);
                ui.end_row();
            }
        });
        for line in &search.unmatched {
            ui.weak(format!("not searchable: {line}"));
        }
        ui.separator();
    }

    fn results_ui(&self, ui: &mut egui::Ui, data: &TradeData) {
        let guard = self.results.lock().unwrap();
        let Some(results) = &*guard else { return };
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
                    Some(p) => ui.label(format!("{} {}", fmt_amount(p.amount), data.currency_name(&p.currency))),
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

fn bound(ui: &mut egui::Ui, label: &str, v: &mut Option<f64>) {
    match v {
        Some(x) => {
            ui.add(egui::DragValue::new(x).prefix(format!("{label} ")).speed(0.5));
        }
        None => {
            ui.label("");
        }
    }
}

fn fmt_amount(a: f64) -> String {
    if a.fract() == 0.0 {
        format!("{a:.0}")
    } else {
        format!("{a:.2}").trim_end_matches('0').to_owned()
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
mod tests {
    use super::*;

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
    }
}
