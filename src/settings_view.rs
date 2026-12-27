//! Settings tab. For now: appearance (pick a base theme, then customise it).

use std::sync::mpsc::Sender;

use eframe::egui::{self, Color32, RichText, Sense, Stroke, Vec2};

use crate::overlay::Overlay;
use crate::settings::{self, AppSettings, OverlaySettings};
use crate::theme::{Backdrop, BaseTheme, FontChoice, Palette, Rgb, backdrop};

const CARD_WIDTH: f32 = 180.0;

pub struct SettingsView {
    settings: AppSettings,
    saved: AppSettings,
    saver: Option<Sender<AppSettings>>,
    path: Option<std::path::PathBuf>,
    load_error: Option<String>,
    /// The palette last applied to the context.
    applied: Option<Palette>,
    // Preview widget state.
    demo_check: bool,
    demo_slider: f32,
    demo_text: String,
}

impl SettingsView {
    pub fn new() -> Self {
        let path = settings::settings_path();
        let (settings, load_error) = AppSettings::load(path.as_deref());
        Self {
            saved: settings.clone(),
            settings,
            saver: path.clone().map(settings::spawn_saver),
            path,
            load_error,
            applied: None,
            demo_check: true,
            demo_slider: 0.6,
            demo_text: "Hello, exile".into(),
        }
    }

    /// Call once per frame: restyles only when the palette changed, and
    /// saves only when the settings changed.
    pub fn sync(&mut self, ctx: &egui::Context) {
        let palette = self.settings.theme.palette();
        if self.applied.as_ref() != Some(&palette) {
            let fonts = |p: &Palette| (p.body_font, p.heading_font, p.mono_font);
            let fonts_changed = self.applied.as_ref().map(fonts) != Some(fonts(&palette));
            palette.apply(ctx, fonts_changed);
            self.applied = Some(palette);
        }
        if self.settings != self.saved {
            self.saved = self.settings.clone();
            if let Some(tx) = &self.saver {
                let _ = tx.send(self.saved.clone());
            }
        }
    }

    /// The palette in effect (base or customised).
    pub fn palette(&self) -> Palette {
        self.settings.theme.palette()
    }

    /// Writes the current settings right away. For shutdown, when the
    /// background saver may not get to run.
    pub fn save_now(&self) {
        if let Some(path) = &self.path
            && let Err(e) = settings::write_atomic(path, &self.settings)
        {
            eprintln!("hoodedlay: couldn't save {}: {e}", path.display());
        }
    }

    pub fn overlay_enabled(&self) -> bool {
        self.settings.overlay.enabled
    }

    pub fn overlay_mut(&mut self) -> &mut OverlaySettings {
        &mut self.settings.overlay
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, overlay: Option<&Overlay>) {
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            if let Some(e) = &self.load_error {
                ui.colored_label(ui.visuals().warn_fg_color, format!("{e}. Using defaults."));
            }
            if let Some(overlay) = overlay {
                overlay.settings_ui(ui, &mut self.settings.overlay);
                ui.add_space(8.0);
                ui.separator();
            }
            ui.heading("Appearance");
            ui.add_space(4.0);
            ui.label("Base theme");
            self.base_cards(ui);
            ui.add_space(8.0);
            ui.separator();
            ui.horizontal(|ui| {
                ui.strong("Customise");
                let custom = self.settings.theme.custom.is_some();
                if custom {
                    ui.weak(format!("(changed from {})", self.settings.theme.base.name()));
                }
                if ui
                    .add_enabled(custom, egui::Button::new(format!("Reset to {}", self.settings.theme.base.name())))
                    .clicked()
                {
                    self.settings.theme.custom = None;
                }
            });
            ui.weak("Changes apply right away. Picking another base theme drops your changes.");
            ui.add_space(4.0);
            ui.columns(2, |cols| {
                self.customise(&mut cols[0]);
                self.preview(&mut cols[1]);
            });
            ui.add_space(8.0);
            egui::CollapsingHeader::new("Font licences").show(ui, |ui| {
                ui.label("The bundled fonts are under the SIL Open Font License 1.1.");
                for (name, text) in crate::theme::fonts::LICENCES {
                    egui::CollapsingHeader::new(name).show(ui, |ui| {
                        ui.add(egui::Label::new(egui::RichText::new(text).small()).wrap());
                    });
                }
            });
        });
    }

    fn base_cards(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(10.0);
            for base in BaseTheme::ALL {
                let p = base.palette();
                let selected = self.settings.theme.base == base;
                // Cards draw in their own colours, whatever the current theme.
                let card_r = p.corner_radius.min(4);
                let frame = egui::Frame::new()
                    .stroke(Stroke::new(
                        if selected { 2.5 } else { 1.0 },
                        rgb(if selected { p.accent } else { p.border }),
                    ))
                    .corner_radius(card_r)
                    .inner_margin(10.0);
                // Reserve a slot now so the card's own backdrop lands under
                // its contents; it's filled once the card's size is known.
                let slot = ui.painter().add(egui::Shape::Noop);
                let resp = frame
                    .show(ui, |ui| ui.vertical(|ui| {
                        ui.set_width(CARD_WIDTH);
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(base.name())
                                    .color(rgb(p.text))
                                    .family(p.heading_font.family())
                                    .size(19.0),
                            );
                            if selected {
                                ui.label(RichText::new("selected").color(rgb(p.accent)).small());
                            }
                        });
                        // Fixed height, so every card is the same size.
                        ui.allocate_ui_with_layout(
                            Vec2::new(CARD_WIDTH, 30.0),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                ui.set_min_height(30.0);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(base.tagline())
                                            .color(rgb(p.text))
                                            .family(p.body_font.family())
                                            .size(12.0),
                                    )
                                    .wrap(),
                                );
                            },
                        );
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            for col in [p.surface, p.accent, p.text, p.success, p.warn, p.error] {
                                let (rect, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                                ui.painter().rect_filled(rect, p.corner_radius.min(8), rgb(col));
                            }
                        });
                        // A tiny button sample in the card's own style.
                        let (rect, _) = ui.allocate_exact_size(Vec2::new(90.0, 22.0), Sense::hover());
                        ui.painter().rect(
                            rect,
                            p.corner_radius,
                            rgb(p.surface),
                            Stroke::new(p.border_width, rgb(p.border)),
                            egui::StrokeKind::Inside,
                        );
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            "Button",
                            egui::FontId::new(13.0, p.body_font.family()),
                            rgb(p.text),
                        );
                    }))
                    .response;
                let bg = resp.rect.shrink(1.0);
                ui.painter()
                    .with_clip_rect(bg)
                    .set(slot, egui::Shape::Vec(backdrop::shapes(bg, &p)));
                let click = ui
                    .interact(resp.rect, ui.scope_id().with(("theme-card", base.name())), Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if click.clicked() && !selected {
                    self.settings.theme.base = base;
                    self.settings.theme.custom = None;
                }
            }
        });
    }

    fn customise(&mut self, ui: &mut egui::Ui) {
        let mut p = self.settings.theme.palette();
        let before = p.clone();
        egui::Grid::new("theme-colours").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
            for (label, hint, col) in [
                ("Background", "Panels", &mut p.background),
                ("Windows", "Floating windows and popups", &mut p.window),
                ("Controls", "Buttons, checkboxes, dropdowns", &mut p.surface),
                ("Fields", "Text boxes and inset areas", &mut p.field),
                ("Text", "", &mut p.text),
                ("Accent", "Selection, links, focus, pressed", &mut p.accent),
                ("Borders", "", &mut p.border),
                ("Warning", "", &mut p.warn),
                ("Error", "", &mut p.error),
                ("Success", "Live and online markers", &mut p.success),
            ] {
                let l = ui.label(label);
                if !hint.is_empty() {
                    l.on_hover_text(hint);
                }
                color_button(ui, col);
                ui.end_row();
            }
            ui.label("Mode");
            ui.horizontal(|ui| {
                ui.selectable_value(&mut p.dark, true, "Dark");
                ui.selectable_value(&mut p.dark, false, "Light");
            });
            ui.end_row();
        });
        ui.add_space(4.0);
        // Sliders carry their own label, which also names them for screen
        // readers.
        ui.add(egui::Slider::new(&mut p.font_size, 11.0..=22.0).step_by(0.5).suffix(" pt").text("Text size"));
        ui.add(egui::Slider::new(&mut p.spacing, 0.7..=1.6).step_by(0.05).suffix("×").text("Spacing"));
        ui.add(egui::Slider::new(&mut p.corner_radius, 0..=16).suffix(" px").text("Corner radius"));
        ui.add(egui::Slider::new(&mut p.border_width, 0.0..=3.0).step_by(0.5).suffix(" px").text("Border width"));

        ui.add_space(8.0);
        ui.strong("Fonts");
        font_picker(ui, "Body font", &mut p.body_font);
        font_picker(ui, "Heading font", &mut p.heading_font);
        font_picker(ui, "Monospace font", &mut p.mono_font);
        ui.add(egui::Slider::new(&mut p.heading_scale, 1.0..=2.2).step_by(0.05).suffix("×").text("Heading size"));

        ui.add_space(8.0);
        ui.strong("Background");
        egui::ComboBox::from_label("Backdrop")
            .selected_text(p.backdrop.label())
            .show_ui(ui, |ui| {
                for b in Backdrop::ALL {
                    ui.selectable_value(&mut p.backdrop, b, b.label());
                }
            });
        ui.add(egui::Slider::new(&mut p.backdrop_strength, 0.0..=1.0).step_by(0.05).text("Backdrop strength"));
        ui.add(egui::Slider::new(&mut p.glow, 0.0..=1.0).step_by(0.05).text("Window glow"))
            .on_hover_text("0 gives windows a plain shadow; higher values glow in the accent colour.");
        if p != before {
            let base = self.settings.theme.base.palette();
            self.settings.theme.custom = (p != base).then_some(p);
        }
    }

    fn preview(&mut self, ui: &mut egui::Ui) {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.strong("Preview");
            ui.horizontal(|ui| {
                let _ = ui.button("Button");
                let _ = ui.selectable_label(true, "Selected");
                let _ = ui.selectable_label(false, "Tab");
            });
            ui.checkbox(&mut self.demo_check, "Checkbox");
            ui.add(egui::Slider::new(&mut self.demo_slider, 0.0..=1.0).text("Slider"));
            ui.horizontal(|ui| {
                let l = ui.label("Text field");
                ui.text_edit_singleline(&mut self.demo_text).labelled_by(l.id);
            });
            ui.add(egui::ProgressBar::new(self.demo_slider).show_percentage().desired_width(220.0));
            let _ = ui.link("A link");
            ui.colored_label(ui.visuals().warn_fg_color, "A warning");
            ui.colored_label(ui.visuals().error_fg_color, "An error");
            ui.horizontal(|ui| {
                let ok = crate::theme::success(ui.ctx());
                crate::theme::dot(ui, ok);
                ui.colored_label(ok, "live");
            });
            ui.weak("Weak text");
            ui.monospace("Monospace 12:34");
            egui::Grid::new("preview-grid").striped(true).show(ui, |ui| {
                for (a, b, t) in [("Epitaph", "Map", "4:42"), ("Apex of Filth", "Campaign", "12:28"), ("Crypt", "Map", "6:05")] {
                    ui.label(a);
                    ui.label(b);
                    ui.label(t);
                    ui.end_row();
                }
            });
        });
    }
}

/// A font dropdown where each option is drawn in its own font.
fn font_picker(ui: &mut egui::Ui, label: &str, value: &mut FontChoice) {
    egui::ComboBox::from_label(label)
        .width(200.0)
        .selected_text(RichText::new(value.label()).family(value.family()))
        .show_ui(ui, |ui| {
            for f in FontChoice::ALL {
                ui.selectable_value(value, f, RichText::new(f.label()).family(f.family()));
            }
        });
}

fn rgb(c: Rgb) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

fn color_button(ui: &mut egui::Ui, col: &mut Rgb) {
    ui.horizontal(|ui| {
        ui.color_edit_button_srgb(col);
        ui.monospace(format!("#{:02x}{:02x}{:02x}", col[0], col[1], col[2]));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::ThemeSettings;
    use egui_kittest::kittest::Queryable;

    impl SettingsView {
        /// No disk: nothing loaded, nothing saved.
        fn detached(theme: ThemeSettings) -> Self {
            let settings = AppSettings { theme, ..Default::default() };
            Self {
                saved: settings.clone(),
                settings,
                saver: None,
                path: None,
                load_error: None,
                applied: None,
                demo_check: true,
                demo_slider: 0.6,
                demo_text: "Hello, exile".into(),
            }
        }
    }

    #[test]
    fn picking_a_base_drops_customisation() {
        let mut p = BaseTheme::Iron.palette();
        p.accent = [1, 2, 3];
        let mut view = SettingsView::detached(ThemeSettings { base: BaseTheme::Iron, custom: Some(p) });
        let mut harness = egui_kittest::Harness::builder()
            .with_size([1200.0, 900.0])
            .build_ui(|ui| {
                view.sync(ui.ctx());
                view.ui(ui, None);
            });
        harness.run();
        harness.get_by_label("Reset to Iron").click();
        harness.run();
        drop(harness);
        assert_eq!(view.settings.theme.custom, None);
    }

    /// Renders the Settings tab in each base theme to PNGs, for eyeballing.
    /// `HOODEDLAY_SHOTS=<dir> cargo test render_themes -- --ignored`
    #[test]
    #[ignore]
    fn render_themes() {
        let dir = std::path::PathBuf::from(
            std::env::var("HOODEDLAY_SHOTS").unwrap_or_else(|_| "target/theme-shots".into()),
        );
        std::fs::create_dir_all(&dir).unwrap();
        for base in BaseTheme::ALL {
            let mut view = SettingsView::detached(ThemeSettings { base, custom: None });
            let mut harness = egui_kittest::Harness::builder()
                .with_size([1200.0, 900.0])
                .build_ui(|ui| {
                    view.sync(ui.ctx());
                    backdrop::paint(ui.painter(), ui.max_rect().expand(8.0), &view.palette());
                    egui::Frame::central_panel(ui.style()).show(ui, |ui| view.ui(ui, None));
                });
            harness.run();
            let img = harness.render().unwrap();
            img.save(dir.join(format!("{}.png", base.name()))).unwrap();
        }
    }
}
