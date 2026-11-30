//! The Trebuchet elixir (the red potion of `app.red.ico`), drawn as vectors so it is sharp at any size and
//! fits both themes. The liquid level can show progress: it rises while Steam downloads.

use crate::theme::{Palette, tint};
use crate::widgets::radial_glow;
use egui::epaint::{Mesh, Vertex, WHITE_UV};
use egui::{Color32, CornerRadius, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, pos2, vec2};

/// Draws the flask into a square of `size`. `level` is the filling (0..=1), `time` moves the bubbles.
pub fn flask(ui: &mut Ui, size: f32, level: f32, time: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    paint_flask(ui.painter(), rect, Palette::current(ui.ctx()), level, time);
    response
}

pub fn paint_flask(painter: &egui::Painter, rect: Rect, p: &Palette, level: f32, time: f32) {
    let s = rect.width();
    let c = pos2(rect.center().x, rect.top() + s * 0.61);
    let r = s * 0.35;
    let glass = if p.dark { Color32::from_white_alpha(22) } else { Color32::from_rgba_premultiplied(40, 30, 20, 14) };
    let outline = if p.dark { Color32::from_white_alpha(150) } else { tint(p.text, 0.55) };

    radial_glow(painter, c, r * 2.1, tint(p.accent, if p.dark { 0.30 } else { 0.18 }));

    // Neck and cork.
    let neck = Rect::from_min_max(pos2(c.x - s * 0.085, rect.top() + s * 0.15), pos2(c.x + s * 0.085, c.y - r * 0.82));
    painter.rect(neck, CornerRadius::same(2), glass, Stroke::new(s * 0.035, outline), egui::StrokeKind::Middle);
    let cork =
        Rect::from_min_max(pos2(c.x - s * 0.105, rect.top() + s * 0.03), pos2(c.x + s * 0.105, rect.top() + s * 0.17));
    let cork_color = if p.dark { Color32::from_rgb(0xA0, 0x6E, 0x48) } else { Color32::from_rgb(0x8E, 0x5B, 0x38) };
    painter.rect_filled(cork, CornerRadius::same((s * 0.04) as u8), cork_color);
    painter.line_segment(
        [pos2(cork.left() + s * 0.03, cork.center().y), pos2(cork.right() - s * 0.03, cork.center().y)],
        Stroke::new(s * 0.012, Color32::from_black_alpha(60)),
    );

    // Body.
    painter.circle_filled(c, r, glass);

    // Liquid: the part of the circle below the level line, lighter at the surface.
    let level = level.clamp(0.05, 0.95);
    let y_level = c.y + r - 2.0 * r * level;
    let theta0 = ((y_level - c.y) / r).clamp(-1.0, 1.0).asin();
    let theta1 = std::f32::consts::PI - theta0;
    let steps = 40;
    let inner = r * 0.93;
    let arc: Vec<Pos2> = (0..=steps)
        .map(|i| {
            let t = theta0 + (theta1 - theta0) * i as f32 / steps as f32;
            pos2(c.x + inner * t.cos(), c.y + inner * t.sin())
        })
        .collect();
    let top = p.accent_hover;
    let bottom = if p.dark { Color32::from_rgb(0x8E, 0x1C, 0x14) } else { Color32::from_rgb(0x8A, 0x1E, 0x12) };
    let color_at = |y: f32| crate::widgets::lerp_color(top, bottom, (y - y_level) / (c.y + r - y_level).max(1.0));
    let mut mesh = Mesh::default();
    let center = pos2(c.x, (y_level + c.y + inner) / 2.0);
    mesh.vertices.push(Vertex { pos: center, uv: WHITE_UV, color: color_at(center.y) });
    for pt in &arc {
        mesh.vertices.push(Vertex { pos: *pt, uv: WHITE_UV, color: color_at(pt.y) });
    }
    for i in 0..arc.len() as u32 - 1 {
        mesh.add_triangle(0, 1 + i, 2 + i);
    }
    mesh.add_triangle(0, arc.len() as u32, 1);
    painter.add(mesh);
    if let (Some(a), Some(b)) = (arc.first(), arc.last()) {
        painter.line_segment([*b, *a], Stroke::new(s * 0.03, tint(Color32::WHITE, 0.35)));
    }

    // Bubbles rising in the liquid.
    for (i, (dx, speed, rad)) in
        [(-0.12f32, 0.35f32, 0.035f32), (0.10, 0.5, 0.025), (0.02, 0.27, 0.02)].iter().enumerate()
    {
        let phase = (time * speed + i as f32 * 0.37).fract();
        let y = egui::lerp(c.y + inner * 0.8..=y_level + s * 0.04, phase);
        if y > y_level + s * 0.03 {
            painter.circle_filled(pos2(c.x + dx * s, y), rad * s, Color32::from_white_alpha(70));
        }
    }

    // Outline and highlight.
    painter.circle_stroke(c, r, Stroke::new(s * 0.035, outline));
    let highlight: Vec<Pos2> = (0..=12)
        .map(|i| {
            let t = (200.0 + i as f32 * 4.5f32).to_radians();
            pos2(c.x + r * 0.68 * t.cos(), c.y + r * 0.68 * t.sin())
        })
        .collect();
    painter
        .add(Shape::line(highlight, Stroke::new(s * 0.05, Color32::from_white_alpha(if p.dark { 150 } else { 200 }))));
}
