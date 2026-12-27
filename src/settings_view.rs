//! Overlay preferences and live appearance editor.

use eframe::egui::{self, Color32, RichText, Sense, Stroke, Vec2};

use crate::overlay::Overlay;
use crate::settings::{self, AppSettings, OverlaySettings};
use crate::theme::{Backdrop, BaseTheme, FontChoice, Palette, Rgb, backdrop};

pub struct SettingsView {
    settings: AppSettings,
    saved: AppSettings,
    saver: Option<settings::Saver>,
    load_error: Option<String>,
    /// The palette last applied to the context.
    applied: Option<Palette>,
    appearance: bool,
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
            saver: path.map(settings::spawn_saver),
            load_error,
            applied: None,
            appearance: false,
            demo_check: true,
            demo_slider: 0.6,
            demo_text: "Hello, exile".into(),
        }
    }

    /// Call once per frame: restyles only when the palette changed, and
    /// saves only when the settings changed.
    pub fn sync(&mut self, ctx: &egui::Context) -> bool {
        let palette = self.settings.theme.palette();
        let changed = self.applied.as_ref() != Some(&palette);
        if changed {
            let fonts = |p: &Palette| (p.body_font, p.heading_font, p.mono_font);
            let fonts_changed = self.applied.as_ref().map(fonts) != Some(fonts(&palette));
            palette.apply(ctx, fonts_changed);
            self.applied = Some(palette);
        }
        self.queue_changes();
        changed
    }

    pub fn overlay_changed(&self) -> bool {
        self.settings.overlay != self.saved.overlay
    }

    pub fn queue_changes(&mut self) {
        if self.settings != self.saved {
            self.saved = self.settings.clone();
            if let Some(tx) = &self.saver {
                tx.queue(self.saved.clone());
            }
        }
    }

    /// The palette in effect (base or customised).
    pub fn palette(&self) -> Palette {
        self.settings.theme.palette()
    }

    /// Include edits from the last frame and wait for the single writer.
    pub fn save_now(&mut self) {
        self.queue_changes();
        if let Some(saver) = self.saver.take() {
            saver.finish();
        }
    }

    pub fn overlay_enabled(&self) -> bool {
        self.settings.overlay.enabled
    }

    pub fn overlay_mut(&mut self) -> &mut OverlaySettings {
        &mut self.settings.overlay
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, overlay: Option<&Overlay>) {
        if overlay.is_some() {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.appearance, false, "Overlay");
                ui.selectable_value(&mut self.appearance, true, "Appearance");
            });
            ui.separator();
        }
        egui::ScrollArea::vertical().id_salt(self.appearance).auto_shrink(false).show(ui, |ui| {
            if let Some(e) = &self.load_error {
                ui.colored_label(ui.visuals().warn_fg_color, format!("{e}. Using defaults."));
            }
            if let Some(overlay) = overlay && !self.appearance {
                overlay.settings_ui(ui, &mut self.settings.overlay);
                return;
            }
            ui.heading("Appearance");
            ui.add_space(4.0);
            ui.label("Choose a base theme");
            self.base_cards(ui);
            ui.add_space(8.0);
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.heading("Customise");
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
            if ui.available_width() >= 39.0 * ui.text_style_height(&egui::TextStyle::Body) {
                ui.columns(2, |cols| {
                    self.customise(&mut cols[0]);
                    self.preview(&mut cols[1]);
                });
            } else {
                egui::CollapsingHeader::new("Live preview").show(ui, |ui| self.preview(ui));
                self.customise(ui);
            }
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
        let gap = 8.0;
        let width = ui.available_width();
        let columns = (((width + gap) / (132.0 + gap)) as usize).clamp(1, BaseTheme::ALL.len());
        let card_width = ((width + gap) / columns as f32 - gap).min(240.0);
        for row in BaseTheme::ALL.chunks(columns) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for &base in row {
                    let p = base.palette();
                    let selected = self.settings.theme.base == base;
                    let (rect, response) = ui.allocate_exact_size(Vec2::new(card_width, 80.0), Sense::click());
                    response.widget_info(|| {
                        egui::WidgetInfo::selected(egui::Role::RadioButton, ui.is_enabled(), selected, base.name())
                    });
                    if ui.is_rect_visible(rect) {
                        let painter = ui.painter_at(rect);
                        backdrop::paint(&painter, rect, &p);
                        let focus = response.hovered() || response.has_focus();
                        let stroke = if selected || focus {
                            Stroke::new(if selected { 2.5 } else { 1.5 }, rgb(p.accent))
                        } else {
                            Stroke::new(1.0, rgb(p.border))
                        };
                        painter.rect_stroke(rect, p.corner_radius.min(4), stroke, egui::StrokeKind::Inside);
                        painter.text(
                            rect.left_top() + Vec2::new(12.0, 14.0),
                            egui::Align2::LEFT_TOP,
                            base.name(),
                            egui::FontId::new(17.0, p.heading_font.family()),
                            rgb(p.text),
                        );
                        if selected {
                            let center = rect.right_top() + Vec2::new(-18.0, 24.0);
                            painter.circle_stroke(center, 6.0, Stroke::new(1.5, rgb(p.accent)));
                            painter.circle_filled(center, 3.0, rgb(p.accent));
                        }
                        let swatch = (rect.width() - 34.0) / 6.0;
                        for (i, col) in [p.surface, p.accent, p.text, p.success, p.warn, p.error].into_iter().enumerate() {
                            let pos = rect.left_bottom() + Vec2::new(12.0 + i as f32 * (swatch + 2.0), -30.0);
                            painter.rect_filled(egui::Rect::from_min_size(pos, Vec2::new(swatch, 15.0)), p.corner_radius.min(4), rgb(col));
                        }
                    }
                    if response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(base.tagline()).clicked() && !selected {
                        self.settings.theme.base = base;
                        self.settings.theme.custom = None;
                    }
                }
            });
        }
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
        egui::Frame::group(ui.style()).inner_margin(ui.spacing().window_margin).show(ui, |ui| {
            ui.strong("Live preview");
            ui.horizontal(|ui| {
                let _ = ui.button("Button");
                let _ = ui.selectable_label(true, "Selected");
                let _ = ui.selectable_label(false, "Tab");
            });
            ui.checkbox(&mut self.demo_check, "Checkbox");
            ui.add(egui::Slider::new(&mut self.demo_slider, 0.0..=1.0).text("Slider"));
            ui.horizontal(|ui| {
                let l = ui.label("Text field");
                ui.add(egui::TextEdit::singleline(&mut self.demo_text).desired_width(ui.available_width())).labelled_by(l.id);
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
                load_error: None,
                applied: None,
                appearance: false,
                demo_check: true,
                demo_slider: 0.6,
                demo_text: "Hello, exile".into(),
            }
        }
    }

    #[test]
    fn reset_drops_customisation() {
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

    #[test]
    fn theme_cards_work_at_default_and_narrow_widths() {
        for width in [760.0, 390.0] {
            let mut view = SettingsView::detached(ThemeSettings { base: BaseTheme::Iron, custom: None });
            let mut harness = egui_kittest::Harness::builder()
                .with_size([width, 620.0])
                .build_ui(|ui| {
                    view.sync(ui.ctx());
                    view.palette().content_frame(ui.style()).show(ui, |ui| view.ui(ui, None));
                });
            harness.run();
            harness.get_by_label("Parchment").click();
            harness.run();
            drop(harness);
            assert_eq!(view.settings.theme.base, BaseTheme::Parchment);
        }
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
            let mut cache = backdrop::Cache::default();
            let mut harness = egui_kittest::Harness::builder()
                .with_size([1200.0, 900.0])
                .build_ui(|ui| {
                    view.sync(ui.ctx());
                    cache.paint(ui.painter(), ui.max_rect().expand(8.0), &view.palette());
                    view.palette().content_frame(ui.style()).show(ui, |ui| view.ui(ui, None));
                });
            harness.run();
            let img = harness.render().unwrap();
            img.save(dir.join(format!("{}.png", base.name()))).unwrap();
        }
    }
}
