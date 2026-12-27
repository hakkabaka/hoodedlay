//! The in-game overlay: a transparent, undecorated, always-on-top viewport
//! over the game window, showing small panels toggled by hotkeys.
//!
//! Two modes:
//! - **Normal**: display only. Every click goes through to the game, and the
//!   overlay never takes focus.
//! - **Focus mode** (a hotkey): the overlay takes the mouse and keyboard.
//!   Panels can be clicked, closed, dragged and resized. Leaving it gives
//!   focus back to the game.
//!
//! It covers the game window, following it when it moves, or the monitor
//! if the game isn't open.
//!
//! It needs X11 (XWayland); `main` picks the X11 backend while the
//! overlay is on. On Hyprland it registers its own window rule (see
//! [`hyprland`]), so it works with no setup.

mod game_window;
pub mod hotkeys;
mod hyprland;
mod keys;
mod tracker;

use std::sync::{Arc, Mutex};

use crate::Views;
use eframe::egui::{
    self, Id, Pos2, Rect, Vec2, ViewportBuilder, ViewportCommand, ViewportId,
};

use crate::price_check::PriceCheck;
use crate::runs_view::RunsView;
use crate::settings::OverlaySettings;
use hotkeys::{Action, Hotkeys};
use tracker::GameTracker;

/// The overlay window's title, which window rules match.
pub const TITLE: &str = "hoodedlay overlay";

const PRICE_SIZE: Vec2 = egui::vec2(380.0, 420.0);
const RUNS_SIZE: Vec2 = egui::vec2(250.0, 170.0);
const MIN_PANEL: Vec2 = egui::vec2(180.0, 80.0);

pub(crate) fn viewport_id() -> ViewportId {
    ViewportId::from_hash_of("hoodedlay-overlay")
}

pub struct Overlay {
    hotkeys: Result<Hotkeys, String>,
    tracker: Option<GameTracker>,
    hyprland: hyprland::Session,
    /// On Hyprland the compositor places the window: the builder keeps the
    /// geometry it opened with, so egui never fights the placement worker.
    opened_at: Option<Rect>,
}

pub(crate) struct Panels {
    show_price: bool,
    focus: bool,
    hyprland: hyprland::Session,
    /// Serialize enter/leave operations on one compositor worker.
    focus_worker: Option<std::sync::mpsc::Sender<bool>>,
    pacer: crate::pacing::Pacer,
}

impl Overlay {
    /// `enabled`: the overlay is on at start. On Hyprland its window rule
    /// is registered then, before the window opens.
    pub fn new(ctx: &egui::Context, enabled: bool) -> Self {
        let wake = ctx.clone();
        let hotkeys = Hotkeys::new(move || wake.request_repaint_of(viewport_id()));
        Self {
            hotkeys,
            tracker: None,
                    hyprland: if enabled { hyprland::setup() } else { hyprland::Session::none() },
            opened_at: None,
        }
    }

    /// Why hotkeys don't work at all, if they don't.
    pub fn hotkeys_error(&self) -> Option<&str> {
        self.hotkeys.as_ref().err().map(String::as_str)
    }

    /// Why this one hotkey isn't bound, if it isn't.
    pub fn hotkey_error(&self, action: Action) -> Option<&str> {
        self.hotkeys.as_ref().ok()?.error(action)
    }

    /// For Settings: whether the game window was found.
    pub fn game_found(&self) -> bool {
        self.tracker.as_ref().and_then(GameTracker::game).is_some()
    }

    /// Keep native hotkey registration on the main thread. The overlay has
    /// its own repaint schedule so a drag never needs a companion frame.
    pub(crate) fn ui(&mut self, ctx: &egui::Context, shared: &Arc<Mutex<Views>>, restyled: bool) {
        let mut views = shared.lock().unwrap();
        let redraw = restyled || views.settings.overlay_changed();
        let Views { settings, price_check, panels, runs } = &mut *views;
        let settings = settings.overlay_mut();
        if let Ok(h) = &mut self.hotkeys {
            if settings.enabled {
                h.set([
                    &settings.price_check_key,
                    &settings.runs_key,
                    &settings.hide_key,
                    &settings.edit_key,
                ]);
            } else {
                h.set(["", "", "", ""]);
            }
        }
        // A custom rectangle never needs game-window discovery.
        let follow = custom_area(settings).is_none();
            self.hyprland.set_follow(follow);
        if settings.enabled && follow {
            self.tracker.get_or_insert_with(|| {
                let wake = ctx.clone();
                            let hyprland = self.hyprland.clone();
                GameTracker::spawn(move || {
                                    hyprland.nudge();
                    wake.request_repaint_of(ViewportId::ROOT);
                })
            });
        } else {
            self.tracker = None;
        }
        if !settings.enabled {
            self.opened_at = None;
            runs.repaint.overlay(false);
            if let Ok(price) = price_check {
                price.repaint.overlay(false);
            }
            if panels.focus {
                panels.set_focus(ctx, false);
            }
            // Not calling `show_viewport_*` closes the window.
            return;
        }

        let events = self.hotkeys.as_ref().ok().map(Hotkeys::events);
        let scale = overlay_scale(ctx);
        let area = self.screen_area(ctx, settings, scale);
        let area = if self.compositor_places() {
            *self.opened_at.get_or_insert(area)
        } else {
            self.opened_at = None;
            area
        };
        let builder = ViewportBuilder::default()
            .with_title(TITLE)
            .with_decorations(false)
            .with_transparent(true)
            .with_always_on_top()
            .with_taskbar(false)
            // On X11 a fixed-size window gets min = max size hints, and
            // Hyprland then refuses to resize it over the game.
            .with_resizable(true)
            .with_position(area.min)
            .with_inner_size(area.size())
            .with_mouse_passthrough(!panels.focus);
        // A backend may invoke the callback inline. Never hold the lock
        // during registration, or keep the app alive through egui's callback.
        drop(views);
        let weak = Arc::downgrade(shared);
        ctx.show_viewport_deferred(viewport_id(), builder, move |ui, _| {
            let Some(shared) = weak.upgrade() else { return };
            let mut views = shared.lock().unwrap();
            views.panels.pacer.wait();
            views.update_price();
            let Views { settings, price_check, panels, runs } = &mut *views;
            let prefs = settings.overlay_mut();
            if !prefs.enabled {
                return;
            }
            let actions = events.as_ref().map(hotkeys::Events::poll).unwrap_or_default();
            panels.actions(ui.ctx(), prefs, price_check.as_mut().ok(), actions);
            panels.draw(ui, ui.ctx().content_rect().size(), prefs, price_check.as_mut().ok(), runs);
            // The first child frame on another monitor can reveal a new
            // DPI. Rebuild the parent-owned geometry at that scale.
            let scale_changed = ui.ctx().pixels_per_point() != scale;
            // Save released drags even when the companion is minimized.
            let edited = settings.overlay_changed();
            if edited {
                settings.queue_changes();
            }
            if edited || scale_changed {
                ui.ctx().request_repaint_of(ViewportId::ROOT);
            }
        });
        if redraw {
            ctx.request_repaint_of(viewport_id());
        }
    }
}

impl Panels {
    pub(crate) fn new(_overlay: &Overlay) -> Self {
        Self {
            show_price: false,
            focus: false,
                    hyprland: _overlay.hyprland.clone(),
                    focus_worker: None,
            pacer: Default::default(),
        }
    }

    pub(crate) fn close_price(&mut self) {
        self.show_price = false;
    }

    fn actions(
        &mut self,
        ctx: &egui::Context,
        settings: &mut OverlaySettings,
        mut price: Option<&mut PriceCheck>,
        actions: Vec<Action>,
    ) {
        for action in actions {
            match action {
                // In focus mode the overlay has the keyboard, so the copy
                // keystroke wouldn't reach the game: the key just closes an
                // open panel.
                Action::PriceCheck if self.focus => self.show_price = !self.show_price,
                // With the panel open, a new item updates it and the item
                // it already shows closes it (no search then).
                Action::PriceCheck => {
                    let open = self.show_price;
                    self.show_price = true;
                    if let Some(p) = price.as_deref_mut() {
                        p.hotkey_check(keys::send_copy, open);
                    }
                }
                Action::ToggleRuns => settings.runs_visible = !settings.runs_visible,
                Action::HidePanels => {
                    self.show_price = false;
                    settings.runs_visible = false;
                }
                Action::FocusMode => self.set_focus(ctx, !self.focus),
            }
        }
    }

    /// Enters or leaves focus mode, moving keyboard focus to the overlay or
    /// back to the game.
    fn set_focus(&mut self, ctx: &egui::Context, on: bool) {
        self.focus = on;
        // Done and Escape run in the child. Restore click-through immediately,
        // even while the parent is minimized and throttled.
        ctx.send_viewport_cmd_to(viewport_id(), ViewportCommand::MousePassthrough(!on));
            if self.hyprland.status() == hyprland::Status::Applied {
            let worker = self.focus_worker.get_or_insert_with(hyprland::focus_worker);
            let _ = worker.send(on);
            return;
        }
        // Elsewhere on X11 the player clicks the game to give it focus back.
        if on {
            ctx.send_viewport_cmd_to(viewport_id(), ViewportCommand::Focus);
        }
    }

    fn draw(
        &mut self,
        ui: &mut egui::Ui,
        size: Vec2,
        settings: &mut OverlaySettings,
        price: Option<&mut PriceCheck>,
        runs: &mut RunsView,
    ) {
        let ctx = ui.ctx().clone();
        let focus = self.focus;
        let mut leave = false;
        if focus {
            // Dim the game, so it's clear clicks now go to the overlay.
            let dim = ui.visuals().extreme_bg_color.gamma_multiply(0.45);
            ctx.layer_painter(egui::LayerId::background()).rect_filled(ctx.content_rect(), 0.0, dim);
            leave = self.banner(&ctx, settings);
            leave |= ctx.input(|i| i.key_pressed(egui::Key::Escape));
        }

        runs.repaint.overlay(settings.runs_visible);
        if let Some(price) = &price {
            price.repaint.overlay(self.show_price);
        }
        if self.show_price {
            let key = settings.price_check_key.clone();
            let place = Place {
                pos: &mut settings.price_pos,
                size: &mut settings.price_size,
                default_pos: egui::pos2(size.x * 0.5 - PRICE_SIZE.x - 40.0, 90.0),
                default_size: PRICE_SIZE,
            };
            let closed = panel(&ctx, "Price check", place, focus, |ui| match price {
                Some(p) => p.overlay_ui(ui, &key),
                None => {
                    ui.colored_label(ui.visuals().error_fg_color, "Price check is unavailable. See the app.");
                }
            });
            if closed {
                self.show_price = false;
            }
        }
        if settings.runs_visible {
            let place = Place {
                pos: &mut settings.runs_pos,
                size: &mut settings.runs_size,
                default_pos: egui::pos2(24.0, size.y * 0.35),
                default_size: RUNS_SIZE,
            };
            if panel(&ctx, "Run timer", place, focus, |ui| runs.overlay_ui(ui)) {
                settings.runs_visible = false;
            }
        }
        if leave {
            self.set_focus(&ctx, false);
        }
    }

    /// The focus mode bar at the top. Returns `true` when Done is clicked.
    fn banner(&mut self, ctx: &egui::Context, settings: &mut OverlaySettings) -> bool {
        let mut done = false;
        egui::Area::new(Id::unique("overlay-focus-banner"))
            .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 16.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::window(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.strong("Focus mode");
                        ui.label("Drag panels to move them, drag their edges to resize.");
                        ui.separator();
                        ui.toggle_value(&mut self.show_price, "Price check");
                        ui.toggle_value(&mut settings.runs_visible, "Run timer");
                        ui.separator();
                        let key = settings.edit_key.trim();
                        let hint = if key.is_empty() { "Esc".to_owned() } else { format!("{key} or Esc") };
                        done = ui.button("Done").on_hover_text(format!("Back to the game ({hint})")).clicked();
                    });
                });
            });
        done
    }

}

impl Overlay {
    fn compositor_places(&self) -> bool {
        self.hyprland.places_overlay()
    }

    /// Where the overlay goes, in points: the area set in Settings, else
    /// over the game window, else the app window's monitor from the top
    /// left of the screen.
    fn screen_area(&self, ctx: &egui::Context, settings: &OverlaySettings, ppp: f32) -> Rect {
        let px_rect = |[x, y, w, h]: [i32; 4]| {
            Rect::from_min_size(
                egui::pos2(x as f32, y as f32) / ppp,
                egui::vec2(w as f32, h as f32) / ppp,
            )
        };
        if let Some(a) = custom_area(settings) {
            return px_rect(a);
        }
        if let Some(g) = self.tracker.as_ref().and_then(GameTracker::game) {
            return px_rect(g);
        }
        let monitor = ctx.input(|i| i.viewport().monitor_size);
        Rect::from_min_size(Pos2::ZERO, monitor.unwrap_or(egui::vec2(1920.0, 1080.0) / ppp))
    }
}

fn custom_area(settings: &OverlaySettings) -> Option<game_window::Geometry> {
    settings.area.filter(|a| a[2] > 0 && a[3] > 0)
}

// egui-winit multiplies both position and size by native DPI and UI zoom.
// Use the child's monitor scale, falling back to the parent's at creation.
fn overlay_scale(ctx: &egui::Context) -> f32 {
    let native = ctx
        .input_for(viewport_id(), |i| i.viewport().native_pixels_per_point)
        .or_else(|| ctx.input(|i| i.viewport().native_pixels_per_point))
        .unwrap_or(1.0);
    (native * ctx.zoom_factor()).max(0.1)
}

/// Where a panel sits and how big it is, as saved in settings.
struct Place<'a> {
    pos: &'a mut Option<[f32; 2]>,
    size: &'a mut Option<[f32; 2]>,
    default_pos: Pos2,
    default_size: Vec2,
}

/// A panel. Fixed in place normally; in focus mode it's outlined, can be
/// dragged and resized (both saved), and has a Close button. Returns `true`
/// when Close was clicked. Content scrolls if the panel is too small for it.
fn panel(
    ctx: &egui::Context,
    title: &str,
    place: Place,
    focus: bool,
    add: impl FnOnce(&mut egui::Ui),
) -> bool {
    let pos = place.pos.map_or(place.default_pos, |[x, y]| egui::pos2(x, y));
    let size = place.size.map_or(place.default_size, |[w, h]| egui::vec2(w, h));
    let style = ctx.global_style();
    let mut frame = egui::Frame::window(&style);
    frame.stroke.width = frame.stroke.width.max(1.0);
    // The same width in both modes, so the outline doesn't change the
    // panel's outer size (which is what gets saved).
    if focus {
        frame.stroke.color = style.visuals.selection.stroke.color;
    }
    let window = egui::Window::new(title)
        .id(Id::unique(("overlay-panel", title)))
        .title_bar(false)
        .collapsible(false)
        .frame(frame)
        .constrain(true);
    let window = if focus {
        window.movable(true).resizable(true).default_pos(pos).default_size(size).min_size(MIN_PANEL)
    } else {
        window.movable(false).current_pos(pos).fixed_size(size)
    };

    let mut close = false;
    let shown = window.show(ctx, |ui| {
        ui.horizontal(|ui| {
            ui.strong(title);
            if focus {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = ui.small_button("Close").clicked();
                });
            }
        });
        ui.separator();
        // Both ways: wide content (long mod names in the filters) scrolls
        // instead of widening the panel past the size the user gave it.
        egui::ScrollArea::both().auto_shrink([false; 2]).show(ui, add);
    });
    if focus
        && let Some(r) = shown
        && !ctx.input(|i| i.pointer.any_down())
    {
        // The outer rect: `default_size` and `fixed_size` take the outer
        // size (frame margins included), so saving the content size would
        // shrink the panel each time it's loaded.
        let rect = r.response.rect;
        let new_pos = [rect.min.x.round(), rect.min.y.round()];
        let new_size = [rect.width().round(), rect.height().round()];
        if *place.pos != Some(new_pos) {
            *place.pos = Some(new_pos);
        }
        if *place.size != Some(new_size) {
            *place.size = Some(new_size);
        }
    }
    close
}

impl Overlay {
    /// The Overlay section of the Settings tab.
    pub fn settings_ui(&self, ui: &mut egui::Ui, s: &mut OverlaySettings) {
        ui.heading("Overlay");
        ui.add_space(4.0);
        ui.checkbox(&mut s.enabled, "Show the in-game overlay");
        ui.weak("The overlay runs the app under X11 (XWayland), like the game. Restart after turning it on or off.");
        ui.label(
            "Price check: hover an item in game and press the price check hotkey. hoodedlay presses Ctrl+C in the \
             game to copy the item (the only key it ever sends), then searches once. Press it on another item \
             to update the panel, or on the same item again to close it.",
        );
        ui.label(
            "The overlay only displays while you play: clicks go to the game. Press the focus mode hotkey to click, \
             close, move or resize panels, then press it again (or Esc) to go back to the game.",
        );
        if let Some(e) = self.hotkeys_error() {
            ui.colored_label(ui.visuals().error_fg_color, e);
        }
        if s.enabled && s.area.is_none() {
            if self.game_found() {
                ui.weak("Covering the game window.");
            } else {
                ui.weak("The game isn't open: the overlay covers this window's monitor until it is.");
            }
        }
            match &self.hyprland.status() {
            hyprland::Status::NotHyprland => {}
            hyprland::Status::Applied => {
                ui.weak("Hyprland: the overlay set up its own window rule (floating, pinned, no focus, no blur).");
            }
            hyprland::Status::Failed(e) => {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    format!("Hyprland: couldn't set the overlay's window rule, so it may be blurred or take focus: {e}"),
                );
            }
        }
        ui.add_space(4.0);
        egui::Grid::new("overlay-hotkeys").num_columns(3).show(ui, |ui| {
            for (action, key) in [
                (Action::PriceCheck, &mut s.price_check_key),
                (Action::ToggleRuns, &mut s.runs_key),
                (Action::HidePanels, &mut s.hide_key),
                (Action::FocusMode, &mut s.edit_key),
            ] {
                ui.label(action.label());
                ui.add_sized(
                    [150.0, ui.spacing().interact_size.y],
                    egui::TextEdit::singleline(key).hint_text("unbound"),
                );
                match self.hotkey_error(action) {
                    Some(e) => ui.colored_label(ui.visuals().error_fg_color, e),
                    None => ui.label(""),
                };
                ui.end_row();
            }
        });
        ui.weak("Write hotkeys like Ctrl+D, Alt+Shift+F2 or F7. Leave one empty to unbind it. Pick keys the game doesn't use: the overlay takes them while it runs.");
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let mut custom = s.area.is_some();
            if ui
                .checkbox(&mut custom, "Custom screen area")
                .on_hover_text("By default the overlay covers the game window, or this window's monitor if the game isn't open.")
                .changed()
            {
                s.area = custom.then_some([0, 0, 1920, 1080]);
            }
            if let Some(a) = &mut s.area {
                for (label, v) in ["x", "y", "width", "height"].into_iter().zip(a.iter_mut()) {
                    ui.add(egui::DragValue::new(v).prefix(format!("{label} ")).suffix(" px"));
                }
            }
        });
        let moved = s.price_pos.is_some() || s.runs_pos.is_some() || s.price_size.is_some() || s.runs_size.is_some();
        if ui.add_enabled(moved, egui::Button::new("Reset panel positions and sizes")).clicked() {
            s.price_pos = None;
            s.runs_pos = None;
            s.price_size = None;
            s.runs_size = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn game_geometry_uses_overlay_monitor_dpi_and_ui_zoom() {
        let ctx = egui::Context::default();
        ctx.set_zoom_factor(1.25);
        let mut input = egui::RawInput::default();
        input.viewports.get_mut(&ViewportId::ROOT).unwrap().native_pixels_per_point = Some(1.0);
        ctx.run_ui(input.clone(), |ui| {
            assert_eq!(overlay_scale(ui.ctx()), 1.25);
        }).textures_delta.clear();
        input.viewport_id = viewport_id();
        input.viewports.insert(viewport_id(), egui::ViewportInfo {
            parent: Some(ViewportId::ROOT),
            native_pixels_per_point: Some(1.5),
            ..Default::default()
        });
        ctx.run_ui(input, |ui| {
            assert_eq!(overlay_scale(ui.ctx()), 1.875);
        }).textures_delta.clear();
    }

    #[test]
    fn drag_commits_on_release_without_parent_frames() {
        use egui::{Event, PointerButton, RawInput};
        let ctx = egui::Context::default();
        ctx.set_embed_viewports(false);
        let saved = Arc::new(Mutex::new(OverlaySettings::default()));
        let id = viewport_id();
        let mut root = ctx.run_ui(RawInput::default(), |ui| {
            let saved = saved.clone();
            ui.ctx().show_viewport_deferred(id, ViewportBuilder::default(), move |ui, _| {
                let mut settings = saved.lock().unwrap();
                let settings = &mut *settings;
                panel(ui.ctx(), "Run timer", Place {
                    pos: &mut settings.runs_pos,
                    size: &mut settings.runs_size,
                    default_pos: egui::pos2(100.0, 100.0),
                    default_size: RUNS_SIZE,
                }, true, |ui| { ui.label("Test"); });
            });
        });
        root.textures_delta.clear();
        let cb = root.viewport_output[&id].viewport_ui_cb.as_ref().unwrap();
        let frame = |events| {
            let mut input = RawInput {
                viewport_id: id,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1000.0, 700.0))),
                events,
                ..Default::default()
            };
            input.viewports.insert(id, egui::ViewportInfo {
                parent: Some(ViewportId::ROOT),
                ..Default::default()
            });
            ctx.run_ui(input, |ui| cb(ui)).textures_delta.clear();
        };
        let button = |pos, pressed| Event::PointerButton {
            pos, pressed, button: PointerButton::Primary, modifiers: egui::Modifiers::NONE,
        };
        let pos = || saved.lock().unwrap().runs_pos.unwrap();
        frame(vec![]);
        frame(vec![]);
        let start = pos();
        let from = egui::pos2(start[0] + 120.0, start[1] + 20.0);
        let to = from + egui::vec2(90.0, 60.0);
        frame(vec![Event::PointerMoved(from)]);
        frame(vec![button(from, true)]);
        frame(vec![Event::PointerMoved(from.lerp(to, 0.5))]);
        frame(vec![Event::PointerMoved(to)]);
        assert_eq!(pos(), start);
        frame(vec![button(to, false)]);
        frame(vec![]);
        assert_eq!(pos(), [start[0] + 90.0, start[1] + 60.0]);
    }

    #[test]
    fn resize_commits_on_release() {
        use egui::{Event, PointerButton, RawInput};
        let ctx = egui::Context::default();
        ctx.set_embed_viewports(false);
        let saved = Arc::new(Mutex::new(OverlaySettings::default()));
        let id = viewport_id();
        let mut root = ctx.run_ui(RawInput::default(), |ui| {
            let saved = saved.clone();
            ui.ctx().show_viewport_deferred(id, ViewportBuilder::default(), move |ui, _| {
                let mut settings = saved.lock().unwrap();
                let settings = &mut *settings;
                panel(ui.ctx(), "Run timer", Place {
                    pos: &mut settings.runs_pos,
                    size: &mut settings.runs_size,
                    default_pos: egui::pos2(100.0, 100.0),
                    default_size: RUNS_SIZE,
                }, true, |ui| { ui.label("Test"); });
            });
        });
        root.textures_delta.clear();
        let cb = root.viewport_output[&id].viewport_ui_cb.as_ref().unwrap();
        let rect = Arc::new(Mutex::new(Rect::NOTHING));
        let frame = |events| {
            let mut input = RawInput {
                viewport_id: id,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1000.0, 700.0))),
                events,
                ..Default::default()
            };
            input.viewports.insert(id, egui::ViewportInfo {
                parent: Some(ViewportId::ROOT),
                ..Default::default()
            });
            ctx.run_ui(input, |ui| cb(ui)).textures_delta.clear();
            *rect.lock().unwrap() = ctx.memory(|m| m.area_rect(Id::unique(("overlay-panel", "Run timer")))).unwrap_or(Rect::NOTHING);
        };
        let button = |pos, pressed| Event::PointerButton {
            pos, pressed, button: PointerButton::Primary, modifiers: egui::Modifiers::NONE,
        };
        frame(vec![]);
        frame(vec![]);
        let before = saved.lock().unwrap().runs_size.unwrap();
        let r = *rect.lock().unwrap();
        eprintln!("panel rect {r:?}, size {before:?}");
        let from = r.right_bottom() - egui::vec2(2.0, 2.0);
        let to = from + egui::vec2(80.0, 50.0);
        frame(vec![Event::PointerMoved(from)]);
        frame(vec![button(from, true)]);
        frame(vec![Event::PointerMoved(from.lerp(to, 0.5))]);
        frame(vec![Event::PointerMoved(to)]);
        frame(vec![button(to, false)]);
        frame(vec![]);
        let after = saved.lock().unwrap().runs_size.unwrap();
        eprintln!("after {after:?} rect {:?}", *rect.lock().unwrap());
        assert_eq!(after, [before[0] + 80.0, before[1] + 50.0]);
        // And smaller again.
        let r = *rect.lock().unwrap();
        let from = r.right_bottom() - egui::vec2(2.0, 2.0);
        let to = from - egui::vec2(60.0, 40.0);
        frame(vec![Event::PointerMoved(from)]);
        frame(vec![button(from, true)]);
        frame(vec![Event::PointerMoved(to)]);
        frame(vec![button(to, false)]);
        frame(vec![]);
        let shrunk = saved.lock().unwrap().runs_size.unwrap();
        eprintln!("shrunk {shrunk:?}");
        assert_eq!(shrunk, [after[0] - 60.0, after[1] - 40.0]);
    }

    #[test]
    fn saved_size_is_stable_and_wide_content_scrolls() {
        let wide = "a very long mod line that is much wider than the panel ".repeat(4);
        let mut harness = egui_kittest::Harness::builder().with_size([1200.0, 800.0]).build_ui_state(
            |ui, (settings, focus): &mut (OverlaySettings, bool)| {
                let place = Place {
                    pos: &mut settings.price_pos,
                    size: &mut settings.price_size,
                    default_pos: egui::pos2(50.0, 50.0),
                    default_size: PRICE_SIZE,
                };
                panel(ui.ctx(), "Price check", place, *focus, |ui| {
                    ui.add(egui::Label::new(&wide).wrap_mode(egui::TextWrapMode::Extend));
                });
            },
            (OverlaySettings::default(), true),
        );
        harness.run();
        let size = || harness.state().0.price_size;
        assert_eq!(size(), Some([PRICE_SIZE.x, PRICE_SIZE.y]));
        // Out of focus mode and back, as when the settings are loaded again.
        harness.state_mut().1 = false;
        harness.run();
        harness.state_mut().1 = true;
        harness.run();
        assert_eq!(harness.state().0.price_size, Some([PRICE_SIZE.x, PRICE_SIZE.y]));
    }

    /// Frame cost of the price panel in focus mode while it's dragged, with
    /// the filters closed and open. Needs the trade data cache.
    /// `cargo test --release overlay_frame_cost -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn overlay_frame_cost() {
        let dir = directories::ProjectDirs::from("", "", "hoodedlay").unwrap().cache_dir().join("trade");
        let read = |n: &str| std::fs::read_to_string(dir.join(format!("{n}.json"))).unwrap();
        let data = crate::trade::data::TradeData::from_json(&read("leagues"), &read("stats"), &read("items"), &read("static")).unwrap();
        let text = "Item Class: Body Armours\nRarity: Rare\nGale Shell\nSovereign Armour\n--------\nArmour: 1200\n--------\n\
                    Item Level: 82\n--------\n+120 to maximum Life\n+40% to Fire Resistance\n+35% to Cold Resistance\n\
                    +28% to Lightning Resistance\n+15% to Chaos Resistance\n80% increased Armour\n+25 to Strength\n\
                    30% increased Stun Threshold\n";
        let price = crate::price_check::PriceCheck::parsed_for_test(data, text);
        let mut settings = OverlaySettings::default();
        let palette = crate::theme::BaseTheme::Iron.palette();
        let mut harness = egui_kittest::Harness::builder().with_size([1920.0, 1080.0]).with_accessibility_check(false).build_ui_state(
            |ui, (price, settings): &mut (crate::price_check::PriceCheck, OverlaySettings)| {
                palette.apply(ui.ctx(), true);
                let place = Place {
                    pos: &mut settings.price_pos,
                    size: &mut settings.price_size,
                    default_pos: egui::pos2(400.0, 90.0),
                    default_size: PRICE_SIZE,
                };
                panel(ui.ctx(), "Price check", place, true, |ui| price.overlay_ui(ui, "Ctrl+D"));
            },
            (price, settings.clone()),
        );
        harness.run();
        let measure = |harness: &mut egui_kittest::Harness<_>, label: &str| {
            let start = egui::pos2(420.0, 100.0);
            harness.hover_at(start);
            harness.step();
            harness.drag_at(start);
            harness.step();
            let n = 200;
            let t = std::time::Instant::now();
            for i in 0..n {
                harness.hover_at(start + egui::vec2(i as f32 % 100.0, 0.0));
                harness.step();
            }
            let per = t.elapsed() / n;
            harness.drop_at(start);
            harness.run();
            eprintln!("{label}: {per:?} per frame");
        };
        measure(&mut harness, "filters closed");
        use egui_kittest::kittest::Queryable;
        harness.get_by_label("Filters").click();
        harness.run();
        measure(&mut harness, "filters open");
        settings = harness.state().1.clone();
        eprintln!("saved {:?} {:?}", settings.price_pos, settings.price_size);
    }

    /// Renders the Overlay settings section to a PNG, for eyeballing.
    /// `HOODEDLAY_SHOTS=<dir> cargo test render_overlay_settings -- --ignored`
    #[test]
    #[ignore]
    fn render_overlay_settings() {
        let dir = std::path::PathBuf::from(
            std::env::var("HOODEDLAY_SHOTS").unwrap_or_else(|_| "target/theme-shots".into()),
        );
        std::fs::create_dir_all(&dir).unwrap();
        let overlay = Overlay::new(&egui::Context::default(), false);
        let mut settings = OverlaySettings::default();
        let palette = crate::theme::BaseTheme::Iron.palette();
        let mut harness = egui_kittest::Harness::builder().with_size([900.0, 560.0]).build_ui(|ui| {
            palette.apply(ui.ctx(), true);
            crate::theme::backdrop::paint(ui.painter(), ui.max_rect().expand(8.0), &palette);
            palette.content_frame(ui.style()).show(ui, |ui| overlay.settings_ui(ui, &mut settings));
        });
        harness.run();
        harness.render().unwrap().save(dir.join("overlay-settings.png")).unwrap();
    }
}
