//! Look and feel: a small palette the user can edit, five base presets, and
//! the mapping from a palette to a full egui `Style`.
//!
//! Each preset sets a whole mood: colours, fonts, a painted backdrop, shape
//! and glow. They're our own designs: no game art, fonts or assets. Fonts
//! are bundled OFL fonts (`fonts`); backdrops are drawn shapes (`backdrop`).

pub mod backdrop;
pub mod fonts;

use eframe::egui::{self, Color32, CornerRadius, FontId, Stroke, TextStyle, Vec2};
use serde::{Deserialize, Serialize};

pub use backdrop::Backdrop;
pub use fonts::FontChoice;

pub type Rgb = [u8; 3];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum BaseTheme {
    #[default]
    Iron,
    Grimoire,
    Sakura,
    Ember,
    Parchment,
}

impl BaseTheme {
    pub const ALL: [BaseTheme; 5] = [
        BaseTheme::Iron,
        BaseTheme::Grimoire,
        BaseTheme::Sakura,
        BaseTheme::Ember,
        BaseTheme::Parchment,
    ];

    pub fn name(self) -> &'static str {
        match self {
            BaseTheme::Iron => "Iron",
            BaseTheme::Grimoire => "Grimoire",
            BaseTheme::Sakura => "Sakura",
            BaseTheme::Ember => "Ember",
            BaseTheme::Parchment => "Parchment",
        }
    }

    pub fn tagline(self) -> &'static str {
        match self {
            BaseTheme::Iron => "Serious. Cold steel, sharp corners, nothing extra.",
            BaseTheme::Grimoire => "Fantasy. Candlelit leather and gold leaf.",
            BaseTheme::Sakura => "Anime. Night city in neon pink and cyan.",
            BaseTheme::Ember => "Corrupted. Ember-orange runes over ash and blood.",
            BaseTheme::Parchment => "Light. Daylight vellum for bright rooms.",
        }
    }

    pub fn palette(self) -> Palette {
        match self {
            BaseTheme::Iron => Palette {
                dark: true,
                background: hex(0x121314),
                window: hex(0x17191b),
                surface: hex(0x26292c),
                field: hex(0x0b0c0d),
                text: hex(0xc9ccce),
                accent: hex(0x8fa3ba),
                border: hex(0x3a3f44),
                warn: hex(0xc9a227),
                error: hex(0xe0625a),
                success: hex(0x74b374),
                corner_radius: 2,
                border_width: 1.0,
                font_size: 14.0,
                spacing: 1.0,
                body_font: FontChoice::IbmPlexSans,
                heading_font: FontChoice::IbmPlexSans,
                mono_font: FontChoice::IbmPlexMono,
                heading_scale: 1.35,
                backdrop: Backdrop::Steel,
                backdrop_strength: 0.7,
                glow: 0.0,
            },
            BaseTheme::Grimoire => Palette {
                dark: true,
                background: hex(0x1a130e),
                window: hex(0x221912),
                surface: hex(0x36271b),
                field: hex(0x0f0b08),
                text: hex(0xe6d3b0),
                accent: hex(0xd2a94e),
                border: hex(0x5e452b),
                warn: hex(0xe8a33c),
                error: hex(0xdd6450),
                success: hex(0x98bb5e),
                corner_radius: 4,
                border_width: 1.5,
                font_size: 15.5,
                spacing: 1.1,
                body_font: FontChoice::EbGaramond,
                heading_font: FontChoice::Cinzel,
                mono_font: FontChoice::Hack,
                heading_scale: 1.5,
                backdrop: Backdrop::Candlelight,
                backdrop_strength: 0.85,
                glow: 0.25,
            },
            BaseTheme::Sakura => Palette {
                dark: true,
                background: hex(0x16132a),
                window: hex(0x1e1a38),
                surface: hex(0x2c2652),
                field: hex(0x0e0c1c),
                text: hex(0xf1ecff),
                accent: hex(0xff5fa2),
                border: hex(0x4d4189),
                warn: hex(0xffd166),
                error: hex(0xff5470),
                success: hex(0x4de3c1),
                corner_radius: 10,
                border_width: 1.5,
                font_size: 15.0,
                spacing: 1.25,
                body_font: FontChoice::Nunito,
                heading_font: FontChoice::NunitoExtraBold,
                mono_font: FontChoice::Hack,
                heading_scale: 1.55,
                backdrop: Backdrop::Petals,
                backdrop_strength: 0.85,
                glow: 0.6,
            },
            BaseTheme::Ember => Palette {
                dark: true,
                background: hex(0x140c0c),
                window: hex(0x1c1111),
                surface: hex(0x311818),
                field: hex(0x0a0505),
                text: hex(0xead8d2),
                accent: hex(0xe0622f),
                border: hex(0x5c2525),
                warn: hex(0xf0a43a),
                error: hex(0xff4a4a),
                success: hex(0x9fc45c),
                corner_radius: 3,
                border_width: 1.0,
                font_size: 14.0,
                spacing: 1.0,
                body_font: FontChoice::AlegreyaSans,
                heading_font: FontChoice::PirataOne,
                mono_font: FontChoice::Hack,
                heading_scale: 1.65,
                backdrop: Backdrop::Embers,
                backdrop_strength: 0.85,
                glow: 0.5,
            },
            BaseTheme::Parchment => Palette {
                dark: false,
                background: hex(0xefe6d2),
                window: hex(0xf6efe0),
                surface: hex(0xe0d3b6),
                field: hex(0xfbf7ee),
                text: hex(0x2b2118),
                accent: hex(0x8f3b1f),
                border: hex(0xb4a07a),
                warn: hex(0x7d5500),
                error: hex(0xa3261c),
                success: hex(0x336a25),
                corner_radius: 4,
                border_width: 1.0,
                font_size: 14.0,
                spacing: 1.05,
                body_font: FontChoice::Alegreya,
                heading_font: FontChoice::ImFellEnglish,
                mono_font: FontChoice::IbmPlexMono,
                heading_scale: 1.6,
                backdrop: Backdrop::Paper,
                backdrop_strength: 0.75,
                glow: 0.0,
            },
        }
    }
}

/// Everything the user can customise. Other shades are derived from it.
/// Fields missing from an older settings file take Iron's values.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Palette {
    /// Starts from egui's dark or light defaults.
    pub dark: bool,
    /// Panels.
    pub background: Rgb,
    /// Floating windows and popups.
    pub window: Rgb,
    /// Buttons, checkboxes, combo boxes.
    pub surface: Rgb,
    /// Text fields and other inset areas.
    pub field: Rgb,
    pub text: Rgb,
    /// Selection, links, focus and the active state.
    pub accent: Rgb,
    pub border: Rgb,
    pub warn: Rgb,
    pub error: Rgb,
    pub success: Rgb,
    pub corner_radius: u8,
    pub border_width: f32,
    /// Body text size in points.
    pub font_size: f32,
    /// Multiplies padding and gaps.
    pub spacing: f32,
    pub body_font: FontChoice,
    pub heading_font: FontChoice,
    pub mono_font: FontChoice,
    /// Heading size as a multiple of the body size.
    pub heading_scale: f32,
    pub backdrop: Backdrop,
    /// 0 is a flat background colour, 1 is the full effect.
    pub backdrop_strength: f32,
    /// 0 is a plain dark shadow under windows; 1 is a bright accent glow.
    pub glow: f32,
}

impl Default for Palette {
    fn default() -> Self {
        BaseTheme::Iron.palette()
    }
}

const fn hex(v: u32) -> Rgb {
    [(v >> 16) as u8, (v >> 8) as u8, v as u8]
}

fn c(rgb: Rgb) -> Color32 {
    Color32::from_rgb(rgb[0], rgb[1], rgb[2])
}

/// `t = 0` is `a`, `t = 1` is `b`.
pub(crate) fn mix(a: Rgb, b: Rgb, t: f32) -> Color32 {
    let ch = |i: usize| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t).round() as u8;
    Color32::from_rgb(ch(0), ch(1), ch(2))
}

impl Palette {
    pub fn success_color(&self) -> Color32 {
        c(self.success)
    }

    /// Builds a whole egui style from the palette.
    pub fn style(&self) -> egui::Style {
        let mut style = egui::Style::default();
        let mut v = if self.dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };
        let r = CornerRadius::same(self.corner_radius);
        let bw = self.border_width;
        let toward = if self.dark { [255, 255, 255] } else { [0, 0, 0] };
        let text = c(self.text);
        let strong_text = mix(self.text, toward, 0.5);

        // Panels are see-through so the painted backdrop shows; the top and
        // bottom bars get a tinted fill from `bar_frame`.
        v.panel_fill = Color32::TRANSPARENT;
        v.window_fill = c(self.window);
        v.extreme_bg_color = c(self.field);
        v.text_edit_bg_color = Some(c(self.field));
        v.faint_bg_color = with_alpha(mix(self.background, self.surface, 0.6), 150);
        v.code.bg_color = c(self.field);
        v.hyperlink_color = mix(self.accent, toward, 0.15);
        v.warn_fg_color = c(self.warn);
        v.error_fg_color = c(self.error);
        v.window_stroke = Stroke::new(bw, c(self.border));
        v.window_corner_radius = CornerRadius::same(self.corner_radius.saturating_add(2));
        v.menu_corner_radius = r;
        v.selection.bg_fill = mix(self.background, self.accent, if self.dark { 0.5 } else { 0.3 });
        v.selection.stroke = Stroke::new(1.0, if self.dark { strong_text } else { c(self.accent) });
        v.text_cursor.stroke = Stroke::new(2.0, c(self.accent));
        let shadow_color = if self.glow > 0.0 {
            with_alpha(c(self.accent), (40.0 + 110.0 * self.glow) as u8)
        } else {
            Color32::from_black_alpha(if self.dark { 110 } else { 40 })
        };
        v.window_shadow = egui::Shadow {
            offset: if self.glow > 0.0 { [0, 0] } else { [4, 8] },
            blur: (14.0 + 16.0 * self.glow) as u8,
            spread: (2.0 * self.glow) as u8,
            color: shadow_color,
        };
        v.popup_shadow = egui::Shadow {
            offset: if self.glow > 0.0 { [0, 0] } else { [2, 4] },
            blur: (8.0 + 8.0 * self.glow) as u8,
            spread: 0,
            color: shadow_color,
        };

        let w = &mut v.widgets;
        w.noninteractive.bg_fill = c(self.window);
        w.noninteractive.weak_bg_fill = c(self.background);
        w.noninteractive.bg_stroke = Stroke::new(bw.min(1.0), c(self.border));
        w.noninteractive.fg_stroke = Stroke::new(1.0, text);
        w.noninteractive.corner_radius = r;

        w.inactive.bg_fill = c(self.surface);
        w.inactive.weak_bg_fill = c(self.surface);
        w.inactive.bg_stroke = Stroke::new(bw, mix(self.surface, self.border, 0.7));
        w.inactive.fg_stroke = Stroke::new(1.0, text);
        w.inactive.corner_radius = r;

        w.hovered.bg_fill = mix(self.surface, self.accent, 0.2);
        w.hovered.weak_bg_fill = mix(self.surface, self.accent, 0.2);
        w.hovered.bg_stroke = Stroke::new(bw, mix(self.border, self.accent, 0.7));
        w.hovered.fg_stroke = Stroke::new(1.5, strong_text);
        w.hovered.corner_radius = r;

        w.active.bg_fill = mix(self.surface, self.accent, 0.38);
        w.active.weak_bg_fill = mix(self.surface, self.accent, 0.38);
        w.active.bg_stroke = Stroke::new(bw, c(self.accent));
        w.active.fg_stroke = Stroke::new(2.0, strong_text);
        w.active.corner_radius = r;

        w.open.bg_fill = mix(self.surface, self.accent, 0.12);
        w.open.weak_bg_fill = mix(self.surface, self.accent, 0.12);
        w.open.bg_stroke = Stroke::new(bw, mix(self.border, self.accent, 0.5));
        w.open.fg_stroke = Stroke::new(1.0, text);
        w.open.corner_radius = r;
        style.visuals = v;

        let fs = self.font_size;
        style.text_styles = [
            (TextStyle::Small, FontId::proportional(fs * 0.75)),
            (TextStyle::Body, FontId::proportional(fs)),
            (TextStyle::Button, FontId::proportional(fs)),
            (TextStyle::Heading, FontId::new(fs * self.heading_scale, fonts::heading_family())),
            (TextStyle::Monospace, FontId::monospace(fs * 0.93)),
        ]
        .into();

        let s = self.spacing;
        let sp = &mut style.spacing;
        sp.item_spacing = Vec2::new(8.0, 5.0) * s;
        sp.button_padding = Vec2::new(10.0, 5.0) * s;
        sp.window_margin = egui::Margin::same((14.0 * s).round() as i8);
        sp.menu_margin = egui::Margin::same((9.0 * s).round() as i8);
        sp.indent = 18.0 * s;
        sp.interact_size = Vec2::new(40.0, (fs + 10.0 * s).max(22.0));
        style
    }

    pub fn content_frame(&self, style: &egui::Style) -> egui::Frame {
        egui::Frame::central_panel(style).inner_margin(self.page_margin(16.0))
    }

    fn page_margin(&self, vertical: f32) -> egui::Margin {
        egui::Margin::symmetric(
            (20.0 * self.spacing).round() as i8,
            (vertical * self.spacing).round() as i8,
        )
    }

    /// The fill for the top and bottom bars: the background, a little
    /// translucent over the backdrop.
    pub fn bar_frame(&self, style: &egui::Style) -> egui::Frame {
        egui::Frame::side_top_panel(style)
            .inner_margin(self.page_margin(10.0))
            .fill(with_alpha(c(self.background), 225))
            .stroke(Stroke::new(1.0, with_alpha(c(self.border), 160)))
    }

    /// Applies the palette to the whole app, in both egui theme slots.
    /// Fonts are only rebuilt when `fonts_changed`, since that redoes the
    /// glyph atlas.
    pub fn apply(&self, ctx: &egui::Context, fonts_changed: bool) {
        if fonts_changed {
            ctx.set_fonts(fonts::definitions(self.body_font, self.heading_font, self.mono_font));
        }
        let style = self.style();
        ctx.set_theme(if self.dark { egui::Theme::Dark } else { egui::Theme::Light });
        ctx.all_styles_mut(|s| *s = style.clone());
        let success = self.success_color();
        ctx.data_mut(|d| d.insert_temp(success_id(), success));
    }
}

fn with_alpha(col: Color32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), a)
}

fn success_id() -> egui::Id {
    egui::Id::unique("hoodedlay-theme-success")
}

/// The theme's "good" colour (live, online…), which egui has no slot for.
pub fn success(ctx: &egui::Context) -> Color32 {
    ctx.data(|d| d.get_temp(success_id()))
        .unwrap_or(Color32::from_rgb(90, 200, 90))
}

/// A filled dot sized to body text, for "live" and "current" markers.
/// Drawn, because egui's default fonts have no `●`.
pub fn dot(ui: &mut egui::Ui, color: Color32) {
    let h = ui.text_style_height(&TextStyle::Body);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(h * 0.6, h), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), h * 0.22, color);
}

/// The saved choice: a base, plus the user's edits if they made any.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ThemeSettings {
    pub base: BaseTheme,
    /// `None` uses the base as-is.
    #[serde(default)]
    pub custom: Option<Palette>,
}

impl ThemeSettings {
    pub fn palette(&self) -> Palette {
        self.custom.clone().unwrap_or_else(|| self.base.palette())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WCAG relative luminance contrast.
    fn contrast(a: Rgb, b: Rgb) -> f32 {
        let lum = |c: Rgb| {
            let ch = |v: u8| {
                let v = v as f32 / 255.0;
                if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * ch(c[0]) + 0.7152 * ch(c[1]) + 0.0722 * ch(c[2])
        };
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    #[test]
    fn presets_are_readable() {
        for base in BaseTheme::ALL {
            let p = base.palette();
            for (what, bg) in [("background", p.background), ("window", p.window), ("field", p.field)] {
                let ratio = contrast(p.text, bg);
                assert!(ratio >= 7.0, "{}: text on {what} is {ratio:.1}:1", base.name());
            }
            assert!(contrast(p.text, p.surface) >= 4.5, "{}: text on surface", base.name());
            for (what, fg) in [("accent", p.accent), ("warn", p.warn), ("error", p.error), ("success", p.success)] {
                let ratio = contrast(fg, p.background);
                assert!(ratio >= 4.5, "{}: {what} on background is {ratio:.1}:1", base.name());
            }
        }
    }

    #[test]
    fn settings_round_trip() {
        let mut s = ThemeSettings { base: BaseTheme::Sakura, custom: None };
        assert_eq!(s.palette(), BaseTheme::Sakura.palette());
        let mut p = s.palette();
        p.accent = [1, 2, 3];
        s.custom = Some(p.clone());
        let json = serde_json::to_string(&s).unwrap();
        let back: ThemeSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.palette(), p);
        // A file from before themes existed still loads.
        let old: ThemeSettings = serde_json::from_str(r#"{"base":"Iron"}"#).unwrap();
        assert_eq!(old.custom, None);
    }
}
