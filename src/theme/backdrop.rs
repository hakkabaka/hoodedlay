//! Painted backgrounds, one per mood. Pure vector shapes (gradients,
//! vignettes, scattered detail), so no image assets. Detail positions come
//! from a fixed seed and are relative to the rect, so nothing jumps between
//! frames or on resize.

use eframe::egui::{Color32, Mesh, Painter, Pos2, Rect, Shape, Stroke, Vec2, pos2, vec2};
use serde::{Deserialize, Serialize};

use super::{Palette, Rgb};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Backdrop {
    #[default]
    Plain,
    /// Brushed metal: fine horizontal grain, cold vignette.
    Steel,
    /// Warm glow from above, dark edges, a thin gilded frame.
    Candlelight,
    /// Dusk gradient, halftone dots, drifting petals.
    Petals,
    /// Glow rising from below, sparks, cracks.
    Embers,
    /// Speckled paper with fibres and aged edges.
    Paper,
}

impl Backdrop {
    pub const ALL: [Backdrop; 6] = [
        Backdrop::Plain,
        Backdrop::Steel,
        Backdrop::Candlelight,
        Backdrop::Petals,
        Backdrop::Embers,
        Backdrop::Paper,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Backdrop::Plain => "Plain",
            Backdrop::Steel => "Brushed steel",
            Backdrop::Candlelight => "Candlelight",
            Backdrop::Petals => "Petals at dusk",
            Backdrop::Embers => "Embers",
            Backdrop::Paper => "Old paper",
        }
    }
}

/// The companion backdrop is static between resizes and theme changes.
/// Reuse its triangles instead of tessellating thousands of details per frame.
#[derive(Default)]
pub struct Cache {
    key: Option<(Rect, f32, Palette)>,
    meshes: Vec<Shape>,
}

impl Cache {
    pub fn paint(&mut self, painter: &Painter, rect: Rect, palette: &Palette) {
        use eframe::egui::epaint::{ClippedShape, Primitive};

        let scale = painter.pixels_per_point();
        if !matches!(&self.key, Some((r, s, p)) if *r == rect && *s == scale && p == palette) {
            let clipped = shapes(rect, palette)
                .into_iter()
                .map(|shape| ClippedShape::new(rect, shape))
                .collect();
            self.meshes = painter.ctx().tessellate(clipped, scale)
                .into_iter()
                .map(|primitive| match primitive.primitive {
                    Primitive::Mesh(mesh) => Shape::mesh(mesh),
                    _ => unreachable!("backdrops only use vector shapes"),
                })
                .collect();
            self.key = Some((rect, scale, palette.clone()));
        }
        painter.extend(self.meshes.iter().cloned());
    }
}

/// Paints the palette's backdrop over `rect`.
pub fn paint(painter: &Painter, rect: Rect, p: &Palette) {
    painter.extend(shapes(rect, p));
}

/// The backdrop as shapes, for painting into a reserved slot (so it ends up
/// under content drawn later).
pub fn shapes(rect: Rect, p: &Palette) -> Vec<Shape> {
    let mut out = Shapes(Vec::new());
    draw(&mut out, rect, p);
    out.0
}

/// Collects shapes with the subset of the `Painter` API the backdrops use.
struct Shapes(Vec<Shape>);

impl Shapes {
    fn add(&mut self, shape: Shape) {
        self.0.push(shape);
    }
    fn rect_filled(&mut self, rect: Rect, r: f32, fill: Color32) {
        self.add(Shape::rect_filled(rect, r, fill));
    }
    fn rect_stroke(&mut self, rect: Rect, r: f32, stroke: Stroke, kind: eframe::egui::StrokeKind) {
        self.add(Shape::rect_stroke(rect, r, stroke, kind));
    }
    fn line_segment(&mut self, pts: [Pos2; 2], stroke: Stroke) {
        self.add(Shape::line_segment(pts, stroke));
    }
    fn circle_filled(&mut self, c: Pos2, r: f32, fill: Color32) {
        self.add(Shape::circle_filled(c, r, fill));
    }
}

fn draw(painter: &mut Shapes, rect: Rect, p: &Palette) {
    let s = p.backdrop_strength.clamp(0.0, 1.0);
    painter.rect_filled(rect, 0.0, rgb(p.background));
    if s <= 0.0 {
        return;
    }
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    match p.backdrop {
        Backdrop::Plain => {}
        Backdrop::Steel => steel(painter, rect, p, s, &mut rng),
        Backdrop::Candlelight => candlelight(painter, rect, p, s),
        Backdrop::Petals => petals(painter, rect, p, s, &mut rng),
        Backdrop::Embers => embers(painter, rect, p, s, &mut rng),
        Backdrop::Paper => paper(painter, rect, p, s, &mut rng),
    }
}

fn steel(painter: &mut Shapes, rect: Rect, p: &Palette, s: f32, rng: &mut Rng) {
    vgrad(painter, rect, alpha([255, 255, 255], 14.0 * s), Color32::TRANSPARENT);
    let mut y = rect.top();
    while y < rect.bottom() {
        let (c, a) = if rng.f32() < 0.5 { ([255, 255, 255], 5.0) } else { ([0, 0, 0], 9.0) };
        let a = a * s * (0.4 + rng.f32());
        painter.line_segment([pos2(rect.left(), y), pos2(rect.right(), y)], Stroke::new(1.0, alpha(c, a)));
        y += 2.0 + (rng.f32() * 2.0).floor();
    }
    // A faint cold sheen from the accent across the top.
    radial(painter, pos2(rect.center().x, rect.top()), vec2(rect.width() * 0.6, rect.height() * 0.35), alpha(p.accent, 16.0 * s));
    vignette(painter, rect, alpha([0, 0, 0], 110.0 * s));
}

fn candlelight(painter: &mut Shapes, rect: Rect, p: &Palette, s: f32) {
    let glow_at = pos2(rect.center().x, rect.top() + rect.height() * 0.28);
    radial(painter, glow_at, vec2(rect.width() * 0.75, rect.height() * 0.65), alpha(p.accent, 34.0 * s));
    radial(painter, glow_at, vec2(rect.width() * 0.3, rect.height() * 0.25), alpha([255, 220, 160], 12.0 * s));
    vignette(painter, rect, alpha([0, 0, 0], 170.0 * s));
    // Gilded double frame with diamond studs.
    let gold = |a: f32| alpha(p.accent, a * s);
    let outer = rect.shrink(7.0);
    let inner = rect.shrink(11.0);
    painter.rect_stroke(outer, 0.0, Stroke::new(1.0, gold(80.0)), eframe::egui::StrokeKind::Inside);
    painter.rect_stroke(inner, 0.0, Stroke::new(1.0, gold(40.0)), eframe::egui::StrokeKind::Inside);
    let studs = [
        outer.left_top(),
        outer.right_top(),
        outer.left_bottom(),
        outer.right_bottom(),
        pos2(outer.center().x, outer.top()),
        pos2(outer.center().x, outer.bottom()),
    ];
    for (i, c) in studs.into_iter().enumerate() {
        let r = if i < 4 { 6.0 } else { 4.0 };
        diamond(painter, c, r, gold(150.0));
        diamond(painter, c, r * 0.45, rgb(p.background));
    }
}

fn petals(painter: &mut Shapes, rect: Rect, p: &Palette, s: f32, rng: &mut Rng) {
    vgrad(painter, rect, Color32::TRANSPARENT, alpha(p.accent, 34.0 * s));
    // A soft moon, top left.
    radial(painter, rect.left_top() + vec2(rect.width() * 0.16, rect.height() * 0.18), Vec2::splat(rect.height() * 0.32), alpha([255, 255, 255], 16.0 * s));
    // Halftone dots fading out from the top-right corner.
    let corner = rect.right_top();
    let reach = rect.width().min(rect.height()) * 0.55;
    let step = 14.0;
    let mut y = rect.top() + step / 2.0;
    while y < rect.top() + reach {
        let mut x = rect.right() - step / 2.0;
        while x > rect.right() - reach {
            let d = (pos2(x, y) - corner).length() / reach;
            if d < 1.0 {
                painter.circle_filled(pos2(x, y), 2.6 * (1.0 - d), alpha(p.success, 60.0 * s * (1.0 - d)));
            }
            x -= step;
        }
        y += step;
    }
    let n = ((rect.area() / 22_000.0) as usize).clamp(12, 60);
    for _ in 0..n {
        let c = pos2(rect.left() + rng.f32() * rect.width(), rect.top() + rng.f32() * rect.height());
        let size = 4.0 + rng.f32() * 7.0;
        let angle = rng.f32() * std::f32::consts::TAU;
        petal(painter, c, size, angle, alpha(p.accent, (35.0 + rng.f32() * 70.0) * s));
    }
}

fn embers(painter: &mut Shapes, rect: Rect, p: &Palette, s: f32, rng: &mut Rng) {
    let lower = Rect::from_min_max(pos2(rect.left(), rect.top() + rect.height() * 0.45), rect.max);
    vgrad(painter, lower, Color32::TRANSPARENT, alpha(p.accent, 58.0 * s));
    radial(painter, pos2(rect.center().x, rect.bottom()), vec2(rect.width() * 0.6, rect.height() * 0.45), alpha(p.error, 40.0 * s));
    // Cracks climbing from the bottom edge.
    for i in 0..5 {
        let mut x = rect.left() + rect.width() * (0.1 + 0.2 * i as f32 + rng.f32() * 0.08);
        let mut y = rect.bottom();
        let mut pts = vec![pos2(x, y)];
        let len = rect.height() * (0.12 + rng.f32() * 0.2);
        while rect.bottom() - y < len {
            x += (rng.f32() - 0.5) * 22.0;
            y -= 8.0 + rng.f32() * 14.0;
            pts.push(pos2(x, y));
        }
        painter.add(Shape::line(pts, Stroke::new(1.3, alpha(p.accent, 70.0 * s))));
    }
    let n = ((rect.area() / 9_000.0) as usize).clamp(30, 160);
    for _ in 0..n {
        let r = rng.f32();
        // Denser and brighter towards the bottom.
        let y = rect.bottom() - rect.height() * r * r;
        let x = rect.left() + rng.f32() * rect.width();
        let heat = 1.0 - r;
        let col = super::mix(p.accent, p.warn, rng.f32());
        painter.circle_filled(pos2(x, y), 0.7 + rng.f32() * 1.6, col.gamma_multiply((0.25 + 0.75 * heat) * s));
    }
    vignette(painter, rect, alpha([0, 0, 0], 150.0 * s));
}

fn paper(painter: &mut Shapes, rect: Rect, p: &Palette, s: f32, rng: &mut Rng) {
    // A few large, faint stains.
    for _ in 0..3 {
        let c = pos2(rect.left() + rng.f32() * rect.width(), rect.top() + rng.f32() * rect.height());
        radial(painter, c, Vec2::splat(80.0 + rng.f32() * 160.0), alpha(p.border, 26.0 * s));
    }
    let n = ((rect.area() / 700.0) as usize).clamp(300, 3500);
    for _ in 0..n {
        let c = pos2(rect.left() + rng.f32() * rect.width(), rect.top() + rng.f32() * rect.height());
        let col = if rng.f32() < 0.6 {
            alpha(p.text, (6.0 + rng.f32() * 12.0) * s)
        } else {
            alpha([255, 255, 255], (18.0 + rng.f32() * 20.0) * s)
        };
        painter.circle_filled(c, 0.4 + rng.f32() * 0.8, col);
    }
    let fibres = ((rect.area() / 9_000.0) as usize).clamp(40, 300);
    for _ in 0..fibres {
        let a = pos2(rect.left() + rng.f32() * rect.width(), rect.top() + rng.f32() * rect.height());
        let angle = rng.f32() * std::f32::consts::TAU;
        let len = 5.0 + rng.f32() * 14.0;
        let b = a + vec2(angle.cos(), angle.sin()) * len;
        painter.line_segment([a, b], Stroke::new(0.6, alpha(p.text, 12.0 * s)));
    }
    vignette(painter, rect, alpha(p.border, 150.0 * s));
}

// ---- primitives ----

fn rgb(c: Rgb) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

fn alpha(c: Rgb, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c[0], c[1], c[2], a.clamp(0.0, 255.0) as u8)
}

fn vgrad(painter: &mut Shapes, rect: Rect, top: Color32, bottom: Color32) {
    let mut m = Mesh::default();
    m.colored_vertex(rect.left_top(), top);
    m.colored_vertex(rect.right_top(), top);
    m.colored_vertex(rect.right_bottom(), bottom);
    m.colored_vertex(rect.left_bottom(), bottom);
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    painter.add(Shape::mesh(m));
}

/// An elliptical glow: `color` at the centre, clear at the rim.
fn radial(painter: &mut Shapes, center: Pos2, radius: Vec2, color: Color32) {
    const N: u32 = 48;
    let mut m = Mesh::default();
    m.colored_vertex(center, color);
    for i in 0..N {
        let t = i as f32 / N as f32 * std::f32::consts::TAU;
        m.colored_vertex(center + vec2(t.cos() * radius.x, t.sin() * radius.y), Color32::TRANSPARENT);
    }
    for i in 0..N {
        m.add_triangle(0, 1 + i, 1 + (i + 1) % N);
    }
    painter.add(Shape::mesh(m));
}

/// Darkens (or tints) towards the edges of `rect`: a band from a clear
/// inner ring (55% size) to `edge` at the border. The outer ring walks the
/// border itself, corners included, so the whole rect is covered.
fn vignette(painter: &mut Shapes, rect: Rect, edge: Color32) {
    const PER_SIDE: u32 = 16;
    let c = rect.center();
    let corners = [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom()];
    let mut m = Mesh::default();
    for side in 0..4 {
        let (a, b) = (corners[side], corners[(side + 1) % 4]);
        for k in 0..PER_SIDE {
            let outer = a + (b - a) * (k as f32 / PER_SIDE as f32);
            m.colored_vertex(c + (outer - c) * 0.55, Color32::TRANSPARENT);
            m.colored_vertex(outer, edge);
        }
    }
    let n = 4 * PER_SIDE;
    for i in 0..n {
        let (a, b) = (2 * i, 2 * i + 1);
        let (c2, d) = (2 * ((i + 1) % n), 2 * ((i + 1) % n) + 1);
        m.add_triangle(a, b, d);
        m.add_triangle(a, d, c2);
    }
    painter.add(Shape::mesh(m));
}

fn diamond(painter: &mut Shapes, c: Pos2, r: f32, fill: Color32) {
    let pts = vec![c + vec2(0.0, -r), c + vec2(r, 0.0), c + vec2(0.0, r), c + vec2(-r, 0.0)];
    painter.add(Shape::convex_polygon(pts, fill, Stroke::NONE));
}

/// A teardrop petal pointing along `angle`.
fn petal(painter: &mut Shapes, c: Pos2, size: f32, angle: f32, fill: Color32) {
    let (sin, cos) = angle.sin_cos();
    let rot = |v: Vec2| c + vec2(v.x * cos - v.y * sin, v.x * sin + v.y * cos);
    let pts = [
        vec2(size, 0.0),
        vec2(size * 0.35, size * 0.42),
        vec2(-size * 0.45, size * 0.38),
        vec2(-size * 0.7, 0.0),
        vec2(-size * 0.45, -size * 0.38),
        vec2(size * 0.35, -size * 0.42),
    ]
    .map(rot)
    .to_vec();
    painter.add(Shape::convex_polygon(pts, fill, Stroke::NONE));
}

/// xorshift64*: tiny, deterministic, good enough for scattering.
struct Rng(u64);

impl Rng {
    fn f32(&mut self) -> f32 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        let v = self.0.wrapping_mul(0x2545_f491_4f6c_dd1d);
        (v >> 40) as f32 / (1u64 << 24) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_backdrops_match_original_triangles_across_themes_and_resizes() {
        use eframe::egui::{Context, RawInput, epaint::Primitive};
        let ctx = Context::default();
        let mut cache = Cache::default();
        for base in crate::theme::BaseTheme::ALL {
            let palette = base.palette();
            for width in [760.0, 960.0] {
                let rect = Rect::from_min_size(Pos2::ZERO, vec2(width, 620.0));
                let mut render = |cached| {
                    let mut output = ctx.run_ui(RawInput { screen_rect: Some(rect), ..Default::default() }, |ui| {
                        if cached {
                            cache.paint(ui.painter(), rect, &palette);
                        } else {
                            paint(ui.painter(), rect, &palette);
                        }
                    });
                    output.textures_delta.clear();
                    ctx.tessellate(output.shapes, output.pixels_per_point)
                        .into_iter()
                        .map(|p| match p.primitive {
                            Primitive::Mesh(mesh) => (p.clip_rect, mesh),
                            _ => unreachable!(),
                        })
                        .collect::<Vec<_>>()
                };
                let original = render(false);
                assert!(!original.is_empty());
                assert!(render(true) == original, "cold cache: {base:?}");
                assert!(render(true) == original, "warm cache: {base:?}");
            }
        }
    }

    #[test]
    fn rng_is_deterministic_and_in_range() {
        let (mut a, mut b) = (Rng(7), Rng(7));
        for _ in 0..1000 {
            let x = a.f32();
            assert_eq!(x, b.f32());
            assert!((0.0..1.0).contains(&x));
        }
    }
}
