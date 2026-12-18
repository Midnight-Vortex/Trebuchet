//! The Trebuchet elixir, the same drawing as the app icon (`assets/icon/trebuchet.svg`), painted as vectors so it
//! can move: the liquid rises while Steam downloads, bubbles climb, the glint twinkles.

use crate::theme::{Palette, tint};
use crate::widgets::{lerp_color, radial_glow};
use egui::epaint::{Mesh, PathShape, Vertex, WHITE_UV};
use egui::{Color32, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, pos2, vec2};
use std::f32::consts::PI;

/// Draws the flask into a square of `size`. `level` is the filling (0..=1), `time` moves bubbles and glint;
/// `busy` makes the glint twinkle.
pub fn flask(ui: &mut Ui, size: f32, level: f32, time: f32, busy: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    paint_flask(ui.painter(), rect, Palette::current(ui.ctx()), level, time, busy);
    response
}

pub fn paint_flask(painter: &egui::Painter, rect: Rect, p: &Palette, level: f32, time: f32, busy: bool) {
    // Coordinates of the SVG (viewBox 512) around the flask, mapped into `rect`.
    let k = rect.width() / 330.0;
    let origin = rect.center();
    let at = |x: f32, y: f32| origin + vec2(x - 268.0, y - 272.0) * k;
    let center = at(256.0, 322.0);
    let (body, inner) = (128.0 * k, 115.0 * k);

    // Bubbles and glint move only while something is under way, and not where effects rest.
    let time = if busy && !crate::window::low_effects() { time } else { 0.0 };
    if !crate::window::low_effects() {
        radial_glow(painter, center, 200.0 * k, tint(p.accent, if p.dark { 0.42 } else { 0.24 }));
    }

    // Glass.
    let glass =
        if p.dark { Color32::from_white_alpha(26) } else { Color32::from_rgba_premultiplied(255, 255, 255, 120) };
    painter.circle_filled(center, body, glass);
    painter.rect_filled(Rect::from_min_max(at(222.0, 140.0), at(290.0, 196.0)), 0.0, glass);

    // Liquid: the part of the inner circle below the level line, lighter at the surface.
    let level = level.clamp(0.08, 0.92);
    let y_level = center.y + inner - 2.0 * inner * level;
    let theta0 = ((y_level - center.y) / inner).clamp(-1.0, 1.0).asin();
    let theta1 = PI - theta0;
    let arc: Vec<Pos2> = (0..=48)
        .map(|i| {
            let t = theta0 + (theta1 - theta0) * i as f32 / 48.0;
            center + vec2(t.cos(), t.sin()) * inner
        })
        .collect();
    let top = Color32::from_rgb(0xFF, 0x6E, 0x58);
    let mid = Color32::from_rgb(0xDE, 0x3A, 0x2A);
    let bottom = Color32::from_rgb(0x7A, 0x14, 0x0D);
    let depth = (center.y + inner - y_level).max(1.0);
    let color_at = |y: f32| {
        let t = ((y - y_level) / depth).clamp(0.0, 1.0);
        if t < 0.4 { lerp_color(top, mid, t / 0.4) } else { lerp_color(mid, bottom, (t - 0.4) / 0.6) }
    };
    let mut mesh = Mesh::default();
    let mid_point = pos2(center.x, (y_level + center.y + inner) / 2.0);
    mesh.vertices.push(Vertex { pos: mid_point, uv: WHITE_UV, color: color_at(mid_point.y) });
    for pt in &arc {
        mesh.vertices.push(Vertex { pos: *pt, uv: WHITE_UV, color: color_at(pt.y) });
    }
    let n = arc.len() as u32;
    for i in 0..n - 1 {
        mesh.add_triangle(0, 1 + i, 2 + i);
    }
    mesh.add_triangle(0, n, 1);
    painter.add(mesh);
    if let (Some(a), Some(b)) = (arc.first(), arc.last()) {
        painter.line_segment([*b, *a], Stroke::new(9.0 * k, Color32::from_rgba_unmultiplied(0xFF, 0x95, 0x7F, 150)));
    }

    // Bubbles climbing to the surface.
    for (i, (dx, speed, radius)) in
        [(-32.0f32, 0.30f32, 12.0f32), (30.0, 0.42, 8.0), (8.0, 0.23, 6.0)].iter().enumerate()
    {
        let phase = (time * speed + i as f32 * 0.37).fract();
        let y = egui::lerp(center.y + inner * 0.85..=y_level + 10.0 * k, phase);
        if y > y_level + 8.0 * k {
            painter.circle_filled(pos2(center.x + dx * k, y), radius * k, Color32::from_white_alpha(100));
        }
    }

    // Outline: neck and body as one line.
    let outline_color =
        if p.dark { Color32::from_rgba_unmultiplied(0xF5, 0xEC, 0xE4, 235) } else { tint(p.text, 0.80) };
    // From the left end of the neck down around the body to the right end (the long way, counterclockwise).
    let start = (-123.4f32).atan2(-34.0);
    let finish = (-123.4f32).atan2(34.0) - 2.0 * PI;
    let mut outline = vec![at(222.0, 140.0)];
    for i in 0..=72 {
        let a = start + (finish - start) * i as f32 / 72.0;
        outline.push(center + vec2(a.cos(), a.sin()) * body);
    }
    outline.push(at(290.0, 140.0));
    painter.add(Shape::Path(PathShape::closed_line(outline, Stroke::new(14.0 * k, outline_color))));

    // Reflections.
    let highlight: Vec<Pos2> = (0..=12)
        .map(|i| {
            let a = (205.0 + i as f32 * 3.75f32).to_radians();
            center + vec2(a.cos(), a.sin()) * 94.0 * k
        })
        .collect();
    painter
        .add(Shape::line(highlight, Stroke::new(14.0 * k, Color32::from_white_alpha(if p.dark { 200 } else { 230 }))));
    painter.line_segment([at(238.0, 156.0), at(238.0, 190.0)], Stroke::new(8.0 * k, Color32::from_white_alpha(110)));

    // Cork.
    let cork = Rect::from_min_max(at(208.0, 94.0), at(304.0, 146.0));
    let cork_top = Color32::from_rgb(0xD6, 0xA1, 0x73);
    let cork_bottom = Color32::from_rgb(0x8B, 0x54, 0x32);
    crate::widgets::rounded_gradient(painter, cork, 15.0 * k, cork_top, cork_bottom);
    painter.line_segment(
        [at(222.0, 120.0), at(290.0, 120.0)],
        Stroke::new(5.0 * k, Color32::from_rgba_unmultiplied(0x5E, 0x37, 0x20, 115)),
    );

    // Glint.
    let twinkle = if busy { 0.75 + 0.25 * (time * 4.0).sin() } else { 1.0 };
    let glint = if p.dark { Color32::from_rgb(0xFF, 0xD9, 0xA6) } else { Color32::from_rgb(0xD9, 0x8A, 0x2B) };
    sparkle(painter, at(372.0, 148.0), 30.0 * k * twinkle, glint);
    sparkle(painter, at(404.0, 208.0), 12.0 * k * (1.8 - twinkle), tint(glint, 0.75));
}

/// A four-pointed star (star-shaped, so a fan from its center fills it).
fn sparkle(painter: &egui::Painter, c: Pos2, r: f32, color: Color32) {
    let w = r * 0.2;
    let points =
        [vec2(0.0, -r), vec2(w, -w), vec2(r, 0.0), vec2(w, w), vec2(0.0, r), vec2(-w, w), vec2(-r, 0.0), vec2(-w, -w)];
    let mut mesh = Mesh::default();
    mesh.vertices.push(Vertex { pos: c, uv: WHITE_UV, color });
    for v in points {
        mesh.vertices.push(Vertex { pos: c + v, uv: WHITE_UV, color });
    }
    for i in 0..8u32 {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % 8);
    }
    painter.add(mesh);
}
