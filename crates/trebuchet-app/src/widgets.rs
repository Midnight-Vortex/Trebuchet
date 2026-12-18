//! Components of the design system. Every panel is built from these, never from raw egui styling.

use crate::theme::{self, Palette, tint};
use egui::epaint::{Mesh, Vertex, WHITE_UV};
use egui::{
    Align2, Color32, CornerRadius, Frame, Id, InnerResponse, Margin, Pos2, Rect, Response, RichText, Sense, Stroke,
    StrokeKind, Ui, Vec2, pos2, vec2,
};
use egui_phosphor::regular as icon;

// ---------------------------------------------------------------------------------------------------------------
// Painting helpers

/// A rectangle filled with a vertical gradient.
pub fn vertical_gradient(painter: &egui::Painter, rect: Rect, top: Color32, bottom: Color32) {
    let mut mesh = Mesh::default();
    for (pos, color) in
        [(rect.left_top(), top), (rect.right_top(), top), (rect.right_bottom(), bottom), (rect.left_bottom(), bottom)]
    {
        mesh.vertices.push(Vertex { pos, uv: WHITE_UV, color });
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(mesh);
}

/// A soft round glow: `color` in the middle, transparent at `radius`.
pub fn radial_glow(painter: &egui::Painter, center: Pos2, radius: f32, color: Color32) {
    let mut mesh = Mesh::default();
    mesh.vertices.push(Vertex { pos: center, uv: WHITE_UV, color });
    let rings = [(0.45, 0.55), (1.0, 0.0)];
    let segments = 48;
    for (r, a) in rings {
        for i in 0..segments {
            let t = i as f32 / segments as f32 * std::f32::consts::TAU;
            let pos = center + vec2(t.cos(), t.sin()) * radius * r;
            mesh.vertices.push(Vertex { pos, uv: WHITE_UV, color: tint(color, a) });
        }
    }
    let ring = |k: u32, i: u32| 1 + k * segments + (i % segments);
    for i in 0..segments {
        mesh.add_triangle(0, ring(0, i), ring(0, i + 1));
        mesh.add_triangle(ring(0, i), ring(1, i), ring(1, i + 1));
        mesh.add_triangle(ring(0, i), ring(1, i + 1), ring(0, i + 1));
    }
    painter.add(mesh);
}

/// Points of a rounded rectangle, clockwise.
fn rounded_points(rect: Rect, r: f32) -> Vec<Pos2> {
    let r = r.min(rect.width() / 2.0).min(rect.height() / 2.0);
    let corners = [
        (pos2(rect.right() - r, rect.top() + r), -90.0f32),
        (pos2(rect.right() - r, rect.bottom() - r), 0.0),
        (pos2(rect.left() + r, rect.bottom() - r), 90.0),
        (pos2(rect.left() + r, rect.top() + r), 180.0),
    ];
    let mut points = Vec::with_capacity(32);
    for (c, start) in corners {
        for i in 0..=6 {
            let a = (start + i as f32 * 15.0).to_radians();
            points.push(c + vec2(a.cos(), a.sin()) * r);
        }
    }
    points
}

/// A rounded rectangle with a diagonal gradient from `from` (top left) to `to` (bottom right).
pub fn rounded_gradient(painter: &egui::Painter, rect: Rect, radius: f32, from: Color32, to: Color32) {
    let mut mesh = Mesh::default();
    let span = (rect.width() + rect.height()).max(1.0);
    let color_at = |p: Pos2| {
        let t = ((p.x - rect.left()) + (p.y - rect.top())) / span;
        lerp_color(from, to, t)
    };
    mesh.vertices.push(Vertex { pos: rect.center(), uv: WHITE_UV, color: color_at(rect.center()) });
    let points = rounded_points(rect, radius);
    for p in &points {
        mesh.vertices.push(Vertex { pos: *p, uv: WHITE_UV, color: color_at(*p) });
    }
    let n = points.len() as u32;
    for i in 0..n {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    painter.add(mesh);
}

pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_premultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}

/// A color from a number, for placeholders (mod thumbnails): same number, same color.
pub fn hue_color(seed: u64, shift: f32, saturation: f32, value: f32) -> Color32 {
    let h = (seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 40) as f32 / (1u64 << 24) as f32;
    egui::ecolor::HsvaGamma { h: (h + shift).fract(), s: saturation, v: value, a: 1.0 }.into()
}

// ---------------------------------------------------------------------------------------------------------------
// Containers

/// A card: the basic surface of every panel.
pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
    let p = Palette::current(ui.ctx());
    // Without the shadow a card barely stands off the background: its edge carries it instead.
    let edge = if crate::window::low_effects() { p.border_strong } else { p.border };
    Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, edge))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(18))
        .shadow(shadow_or_none(p.card_shadow))
        .show(ui, add)
}

/// A shadow, or none where effects rest (drawn by the CPU, big blurred areas are the dearest thing to draw).
pub fn shadow_or_none(shadow: egui::Shadow) -> egui::Shadow {
    if crate::window::low_effects() { egui::Shadow::NONE } else { shadow }
}

/// Text in the color of a state, mixed toward the text color so it stays readable on its soft background.
pub fn tone_text(p: &Palette, color: Color32) -> Color32 {
    lerp_color(color, p.text, if p.dark { 0.2 } else { 0.45 })
}

/// The ring of the widget that has the keyboard focus.
pub fn focus_ring(ui: &Ui, response: &Response, rect: Rect, radius: u8) {
    if response.has_focus() {
        let p = Palette::current(ui.ctx());
        ui.painter().rect_stroke(
            rect.expand(2.5),
            CornerRadius::same(radius.saturating_add(3)),
            Stroke::new(1.5, p.accent),
            StrokeKind::Outside,
        );
    }
}

/// A card with a colored edge on the left, like the status bar of the original mod rows.
pub fn status_card<R>(ui: &mut Ui, edge: Color32, add: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
    let response = card(ui, add);
    let rect = response.response.rect;
    let bar =
        Rect::from_min_max(pos2(rect.left() + 1.0, rect.top() + 18.0), pos2(rect.left() + 4.0, rect.bottom() - 18.0));
    ui.painter().rect_filled(bar, CornerRadius::same(2), edge);
    response
}

/// Title and subtitle of a section, actions on the right.
/// In a narrow window the actions move below the title instead of covering it.
pub fn section_header(ui: &mut Ui, title: &str, subtitle: Option<&str>, actions: impl FnOnce(&mut Ui)) {
    let p = Palette::current(ui.ctx());
    let heading = |ui: &mut Ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(RichText::new(title).font(theme::semibold(16.0)).color(p.text));
            if let Some(sub) = subtitle {
                ui.label(RichText::new(sub).font(theme::regular(12.5)).color(p.text_muted));
            }
        });
    };
    if ui.available_width() < 1000.0 {
        heading(ui);
        // A row of its own, only as high as the buttons.
        let width = ui.available_width();
        ui.allocate_ui_with_layout(vec2(width, 0.0), egui::Layout::right_to_left(egui::Align::Center), actions);
    } else {
        ui.horizontal(|ui| {
            heading(ui);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), actions);
        });
    }
}

/// A small label in capitals above a value or a control.
pub fn caps(ui: &mut Ui, text: &str) -> Response {
    let p = Palette::current(ui.ctx());
    ui.label(
        RichText::new(text.to_uppercase()).font(theme::semibold(10.5)).color(p.text_muted).extra_letter_spacing(0.8),
    )
}

/// A labelled control: caps label, control below.
pub fn field<R>(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 5.0;
        caps(ui, label);
        add(ui)
    })
    .inner
}

// ---------------------------------------------------------------------------------------------------------------
// Buttons

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

/// A button with an optional icon. Disabled buttons fade.
pub fn button(ui: &mut Ui, kind: Kind, glyph: Option<&str>, text: &str) -> Response {
    button_enabled(ui, kind, glyph, text, true)
}

pub fn button_enabled(ui: &mut Ui, kind: Kind, glyph: Option<&str>, text: &str, enabled: bool) -> Response {
    let p = Palette::current(ui.ctx());
    let label = match glyph {
        Some(g) if text.is_empty() => g.to_owned(),
        Some(g) => format!("{g}  {text}"),
        None => text.to_owned(),
    };
    // A lone icon in the size of the icon grid, not of the text beside it.
    let font =
        if text.is_empty() && glyph.is_some() { egui::FontId::proportional(17.0) } else { theme::semibold(13.5) };
    let galley = ui.painter().layout_no_wrap(label, font, Color32::PLACEHOLDER);
    let pad = if text.is_empty() { vec2(9.0, 8.0) } else { vec2(14.0, 8.0) };
    let size = vec2((galley.size().x + pad.x * 2.0).max(34.0), 34.0);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    if ui.is_rect_visible(rect) {
        let hovered = enabled && response.hovered();
        let pressed = enabled && response.is_pointer_button_down_on();
        let (fill, stroke, fg) = match kind {
            Kind::Primary => (if hovered { p.primary_hover } else { p.primary }, Stroke::NONE, p.on_accent),
            Kind::Secondary => (
                if hovered { p.raised } else { p.well },
                Stroke::new(1.0, if hovered { p.border_strong } else { p.border }),
                p.text,
            ),
            Kind::Ghost => (if hovered { p.raised } else { Color32::TRANSPARENT }, Stroke::NONE, p.text_muted),
            Kind::Danger => {
                (if hovered { tint(p.danger, 0.26) } else { p.soft(p.danger) }, Stroke::NONE, tone_text(p, p.danger))
            }
        };
        let rect = if pressed { rect.shrink(0.5) } else { rect };
        let alpha = if enabled { 1.0 } else { 0.4 };
        let painter = ui.painter();
        if kind == Kind::Primary && enabled && !crate::window::low_effects() {
            // A faint glow under the primary action: the elixir shines.
            painter.rect_filled(
                rect.translate(vec2(0.0, 2.0)).expand(1.0),
                CornerRadius::same(10),
                tint(p.accent, 0.18),
            );
        }
        painter.rect(rect, CornerRadius::same(9), tint(fill, alpha), stroke, StrokeKind::Inside);
        let fg = if kind == Kind::Ghost && hovered { p.text } else { fg };
        painter.galley(rect.center() - galley.size() / 2.0, galley, tint(fg, alpha));
        focus_ring(ui, &response, rect, 9);
    }
    if enabled { response.on_hover_cursor(egui::CursorIcon::PointingHand) } else { response }
}

/// A square icon button with a tooltip.
pub fn icon_button(ui: &mut Ui, glyph: &str, tooltip: &str) -> Response {
    button(ui, Kind::Ghost, Some(glyph), "").on_hover_text(tooltip)
}

// ---------------------------------------------------------------------------------------------------------------
// States

/// What a status pill shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tone {
    Success,
    Warning,
    Info,
    Danger,
    Purple,
    Neutral,
    Accent,
}

impl Tone {
    pub fn color(self, p: &Palette) -> Color32 {
        match self {
            Tone::Success => p.success,
            Tone::Warning => p.warning,
            Tone::Info => p.info,
            Tone::Danger => p.danger,
            Tone::Purple => p.purple,
            Tone::Neutral => p.neutral,
            Tone::Accent => p.accent,
        }
    }
}

/// Asks for the next frame of an animation: about 15 a second while the window has the focus, else one a second
/// (values still move on, the movement rests), so a window in the background next to a running game costs next to
/// nothing.
pub fn animate(ctx: &egui::Context) {
    // Drawn by the CPU, a frame costs real processor time: the movement rests there as well.
    let moving = ctx.input(|i| i.focused) && !crate::window::low_effects();
    ctx.request_repaint_after(std::time::Duration::from_millis(if moving { 66 } else { 1000 }));
}

/// The time of a small movement (a switch, a segment): none where effects rest, the target is drawn at once.
pub fn motion_time(seconds: f32) -> f32 {
    if crate::window::low_effects() { 0.0 } else { seconds }
}

/// A turning arc for work under way, at the pace of [`animate`] (egui's spinner draws as often as the screen
/// refreshes).
pub fn spinner(ui: &mut Ui, size: f32, color: Color32) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    if ui.is_rect_visible(rect) {
        // Where effects rest the arc stands still: it shows the work, the next change of state redraws it.
        let still = crate::window::low_effects();
        let turn = if still { 0.0 } else { ui.input(|i| i.time) as f32 * std::f32::consts::TAU * 0.8 };
        let radius = size / 2.0 - 1.5;
        let points: Vec<Pos2> = (0..=24)
            .map(|i| {
                let angle = turn + i as f32 / 24.0 * std::f32::consts::TAU * 0.7;
                rect.center() + vec2(angle.cos(), angle.sin()) * radius
            })
            .collect();
        ui.painter().add(egui::Shape::line(points, Stroke::new(2.0, color)));
        if !still {
            animate(ui.ctx());
        }
    }
    response
}

/// A rounded label with a dot. `pulse` lets the dot breathe (something is in progress).
pub fn pill(ui: &mut Ui, tone: Tone, text: &str, pulse: bool) -> Response {
    let p = Palette::current(ui.ctx());
    let color = tone.color(p);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), theme::semibold(12.0), tone_text(p, color));
    let size = vec2(galley.size().x + 30.0, 24.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(12), p.soft(color));
    let dot = pos2(rect.left() + 13.0, rect.center().y);
    if pulse && !crate::window::low_effects() {
        let t = ui.input(|i| i.time) as f32;
        let wave = (t * 3.0).sin() * 0.5 + 0.5;
        painter.circle_filled(dot, 3.5 + wave * 3.5, tint(color, 0.35 * (1.0 - wave)));
        animate(ui.ctx());
    }
    painter.circle_filled(dot, 3.5, color);
    painter.galley(pos2(rect.left() + 22.0, rect.center().y - galley.size().y / 2.0), galley, Color32::PLACEHOLDER);
    response
}

/// A small chip without a dot (tags, counts).
pub fn chip(ui: &mut Ui, tone: Tone, text: &str) -> Response {
    let p = Palette::current(ui.ctx());
    let color = tone.color(p);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), theme::semibold(11.0), tone_text(p, color));
    let (rect, response) = ui.allocate_exact_size(galley.size() + vec2(14.0, 6.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(6), p.soft(color));
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, Color32::PLACEHOLDER);
    response
}

/// A rounded progress bar. `value` is 0..=1.
pub fn progress(ui: &mut Ui, value: f32, color: Color32, width: f32) -> Response {
    let p = Palette::current(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(vec2(width, 6.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(3), p.well);
    let fill = Rect::from_min_size(rect.min, vec2(rect.width() * value.clamp(0.0, 1.0), rect.height()));
    if fill.width() > 0.5 {
        if crate::window::low_effects() {
            painter.rect_filled(fill, CornerRadius::same(3), color);
        } else {
            rounded_gradient(painter, fill, 3.0, tint(color, 0.75), color);
        }
    }
    response
}

/// A switch. Returns the response; `on` is flipped on click.
pub fn toggle(ui: &mut Ui, on: &mut bool) -> Response {
    let p = Palette::current(ui.ctx());
    let (rect, mut response) = ui.allocate_exact_size(vec2(38.0, 22.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let t = ui.ctx().animate_bool_with_time(response.id, *on, motion_time(0.15));
    let painter = ui.painter();
    let track = lerp_color(p.border_strong, p.accent, t);
    painter.rect_filled(rect, CornerRadius::same(11), track);
    let x = egui::lerp(rect.left() + 11.0..=rect.right() - 11.0, t);
    painter.circle_filled(pos2(x, rect.center().y + 0.5), 8.5, Color32::from_black_alpha(40));
    painter.circle_filled(pos2(x, rect.center().y), 8.0, Color32::WHITE);
    focus_ring(ui, &response, rect, 11);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Segments to choose one of several options (theme, backend, sort order).
pub fn segmented(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    options: &[(&str, &str)],
    selected: &mut usize,
) -> Response {
    let p = Palette::current(ui.ctx());
    let font = theme::semibold(13.0);
    let galleys: Vec<_> = options
        .iter()
        .map(|(g, t)| {
            let text = match (g.is_empty(), t.is_empty()) {
                (true, _) => (*t).to_owned(),
                (false, true) => (*g).to_owned(),
                (false, false) => format!("{g}  {t}"),
            };
            ui.painter().layout_no_wrap(text, font.clone(), Color32::PLACEHOLDER)
        })
        .collect();
    let widths: Vec<f32> = galleys.iter().map(|g| g.size().x + 26.0).collect();
    let total = vec2(widths.iter().sum::<f32>() + 6.0, 34.0);
    let (rect, mut response) = ui.allocate_exact_size(total, Sense::hover());
    let painter = ui.painter().clone();
    painter.rect(rect, CornerRadius::same(10), p.well, Stroke::new(1.0, p.border), StrokeKind::Inside);

    let mut x = rect.left() + 3.0;
    let mut slots = Vec::new();
    for w in &widths {
        slots.push(Rect::from_min_size(pos2(x, rect.top() + 3.0), vec2(*w, rect.height() - 6.0)));
        x += w;
    }
    let id = ui.scope_id().with(id);
    let target = slots[(*selected).min(slots.len() - 1)];
    let left = ui.ctx().animate_value_with_time(id.with("x"), target.left(), motion_time(0.15));
    let width = ui.ctx().animate_value_with_time(id.with("w"), target.width(), motion_time(0.15));
    let knob = Rect::from_min_size(pos2(left, target.top()), vec2(width, target.height()));
    painter.rect_filled(
        knob.translate(vec2(0.0, 1.0)),
        CornerRadius::same(8),
        Color32::from_black_alpha(if p.dark { 60 } else { 14 }),
    );
    painter.rect(knob, CornerRadius::same(8), p.raised, Stroke::new(1.0, p.border_strong), StrokeKind::Inside);

    for (i, (slot, galley)) in slots.iter().zip(galleys).enumerate() {
        let r = ui.interact(*slot, id.with(i), Sense::click());
        if r.clicked() && *selected != i {
            *selected = i;
            response.mark_changed();
        }
        let color = if i == *selected {
            p.text
        } else if r.hovered() {
            lerp_color(p.text_muted, p.text, 0.5)
        } else {
            p.text_muted
        };
        painter.galley(slot.center() - galley.size() / 2.0, galley, color);
        focus_ring(ui, &r, *slot, 8);
        if r.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
    }
    response
}

/// A search field with a magnifier.
pub fn search_field(ui: &mut Ui, text: &mut String, hint: &str, width: f32) -> Response {
    let p = Palette::current(ui.ctx());
    let shown = Frame::new()
        .fill(p.well)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::symmetric(10, 0))
        .show(ui, |ui| {
            ui.set_height(32.0);
            ui.horizontal_centered(|ui| {
                ui.label(RichText::new(icon::MAGNIFYING_GLASS).size(15.0).color(p.text_muted));
                // The text row centered on the axis of the magnifier, not the whole field of the editor.
                ui.add(
                    egui::TextEdit::singleline(text)
                        .hint_text(RichText::new(hint).color(p.text_muted))
                        .frame(Frame::NONE)
                        .margin(Margin::symmetric(0, 0))
                        .align(Align2::LEFT_CENTER)
                        .min_size(vec2(0.0, 32.0))
                        .desired_width(width - 40.0),
                )
            })
            .inner
        });
    let response = shown.inner;
    if response.has_focus() {
        ui.painter().rect_stroke(shown.response.rect, 9.0, Stroke::new(1.5, p.accent), StrokeKind::Inside);
    }
    response
}

// ---------------------------------------------------------------------------------------------------------------
// Data display

/// A tile with an icon, a label, a large value and a line below.
pub fn stat_tile(ui: &mut Ui, glyph: &str, tone: Tone, label: &str, value: &str, sub: &str) {
    let p = Palette::current(ui.ctx());
    card(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal(|ui| {
            icon_tile(ui, glyph, tone.color(p), 40.0);
            ui.add_space(4.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                caps(ui, label);
                ui.label(RichText::new(value).font(theme::bold(22.0)).color(p.text));
                ui.label(RichText::new(sub).font(theme::regular(12.0)).color(p.text_muted));
            });
        });
    });
}

/// An icon on a soft rounded square of its color.
pub fn icon_tile(ui: &mut Ui, glyph: &str, color: Color32, size: f32) -> Response {
    let p = Palette::current(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    if crate::window::low_effects() {
        ui.painter().rect_filled(rect, size * 0.28, p.soft(color));
    } else {
        rounded_gradient(ui.painter(), rect, size * 0.28, tint(color, if p.dark { 0.26 } else { 0.20 }), p.soft(color));
    }
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, glyph, egui::FontId::proportional(size * 0.5), color);
    response
}

/// A small line chart with a soft area below it, from 0 to the highest value (CPU %).
pub fn sparkline(ui: &mut Ui, values: &[f32], color: Color32, size: Vec2) -> Response {
    let max = values.iter().copied().fold(1.0f32, f32::max);
    sparkline_in(ui, values, color, size, 0.0, max)
}

/// A sparkline over the range of its values, so small changes of a large value show (memory).
pub fn sparkline_tight(ui: &mut Ui, values: &[f32], color: Color32, size: Vec2) -> Response {
    let lo = values.iter().copied().fold(f32::INFINITY, f32::min);
    let hi = values.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let pad = ((hi - lo) * 0.25).max(hi.abs() * 0.01).max(0.001);
    sparkline_in(ui, values, color, size, lo - pad, hi + pad)
}

fn sparkline_in(ui: &mut Ui, values: &[f32], color: Color32, size: Vec2, lo: f32, hi: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    if values.len() < 2 || hi.partial_cmp(&lo) != Some(std::cmp::Ordering::Greater) {
        return response;
    }
    let points: Vec<Pos2> = values
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let x = rect.left() + rect.width() * i as f32 / (values.len() - 1) as f32;
            let y = rect.bottom() - rect.height() * ((v - lo) / (hi - lo)).clamp(0.0, 1.0) * 0.9;
            pos2(x, y)
        })
        .collect();
    let mut mesh = Mesh::default();
    for p in &points {
        mesh.vertices.push(Vertex { pos: *p, uv: WHITE_UV, color: tint(color, 0.28) });
        mesh.vertices.push(Vertex { pos: pos2(p.x, rect.bottom()), uv: WHITE_UV, color: tint(color, 0.0) });
    }
    for i in 0..points.len() as u32 - 1 {
        let (a, b, c, d) = (i * 2, i * 2 + 1, i * 2 + 2, i * 2 + 3);
        mesh.add_triangle(a, b, c);
        mesh.add_triangle(b, d, c);
    }
    let painter = ui.painter();
    painter.add(mesh);
    painter.add(egui::Shape::line(points.clone(), Stroke::new(1.6, color)));
    if let Some(last) = points.last() {
        painter.circle_filled(*last, 2.5, color);
    }
    response
}

/// A placeholder picture for a mod: a gradient of a color derived from its ID with its initial.
pub fn mod_thumb(ui: &mut Ui, seed: u64, title: &str, size: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let a = hue_color(seed, 0.0, 0.50, 0.86);
    let b = hue_color(seed, 0.08, 0.72, 0.50);
    rounded_gradient(ui.painter(), rect, 9.0, a, b);
    let initial: String =
        title.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_default();
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        initial,
        theme::bold(size * 0.42),
        Color32::from_white_alpha(235),
    );
    response
}

/// The preview picture of a mod in the size and roundness of [`mod_thumb`], with a thin border.
pub fn mod_picture(ui: &mut Ui, texture: &egui::TextureHandle, size: f32) -> Response {
    let p = Palette::current(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    egui::Image::new(texture).corner_radius(9).paint_at(ui, rect);
    ui.painter().rect_stroke(rect, 9.0, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
    response
}

/// The large icon of an empty state on its soft glow (no glow where effects rest).
fn empty_icon(ui: &mut Ui, glyph: &str, color: Color32) {
    let p = Palette::current(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(120.0), Sense::hover());
    if !crate::window::low_effects() {
        radial_glow(ui.painter(), rect.center(), 60.0, tint(color, if p.dark { 0.22 } else { 0.16 }));
    }
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, glyph, egui::FontId::proportional(46.0), color);
}

/// An empty state in the color of a state (a search that went wrong shows as a warning).
pub fn empty_state_toned(ui: &mut Ui, tone: Tone, glyph: &str, title: &str, text: &str) {
    let p = Palette::current(ui.ctx());
    ui.vertical_centered(|ui| {
        ui.add_space(36.0);
        empty_icon(ui, glyph, tone.color(p));
        ui.add_space(6.0);
        ui.label(RichText::new(title).font(theme::bold(20.0)).color(p.text));
        ui.add_space(2.0);
        ui.label(RichText::new(text).font(theme::regular(13.5)).color(p.text_muted));
    });
}

/// An empty state: a large icon, a title and a text, centered.
pub fn empty_state(ui: &mut Ui, glyph: &str, title: &str, text: &str, bullets: &[&str]) {
    let p = Palette::current(ui.ctx());
    ui.vertical_centered(|ui| {
        ui.add_space(36.0);
        empty_icon(ui, glyph, p.accent);
        ui.add_space(6.0);
        ui.label(RichText::new(title).font(theme::bold(20.0)).color(p.text));
        ui.add_space(2.0);
        ui.label(RichText::new(text).font(theme::regular(13.5)).color(p.text_muted));
        if !bullets.is_empty() {
            ui.add_space(14.0);
            ui.allocate_ui(vec2(520.0, 0.0), |ui| {
                card(ui, |ui| {
                    ui.set_width(480.0);
                    for b in bullets {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(icon::CHECK_CIRCLE).color(p.text_faint));
                            ui.label(RichText::new(*b).font(theme::regular(13.0)).color(p.text_muted));
                        });
                    }
                });
            });
        }
    });
}

/// Name of a download backend as the user reads it.
pub fn backend_name(kind: trebuchet_steam::BackendKind) -> &'static str {
    match kind {
        trebuchet_steam::BackendKind::Steamroom => "steamroom",
        trebuchet_steam::BackendKind::DepotDownloader => "DepotDownloader",
    }
}

/// A slider in the look of the design: thin rail, white knob with an accent ring.
pub fn slider<N: egui::emath::Numeric>(
    ui: &mut Ui,
    value: &mut N,
    range: std::ops::RangeInclusive<N>,
    step: f64,
    width: f32,
) -> Response {
    let p = Palette::current(ui.ctx());
    ui.scope(|ui| {
        ui.spacing_mut().slider_width = width;
        ui.spacing_mut().interact_size.y = 20.0;
        let v = ui.visuals_mut();
        for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active] {
            w.bg_fill = Color32::WHITE;
            w.fg_stroke = Stroke::new(2.0, p.accent);
            w.bg_stroke = Stroke::new(1.0, p.border);
        }
        v.selection.bg_fill = p.accent;
        ui.add(egui::Slider::new(value, range).step_by(step).show_value(false))
    })
    .inner
}

/// An ID for widget state that is stable across frames.
pub fn sid(parts: impl std::hash::Hash + std::fmt::Debug) -> Id {
    Id::unique(("trebuchet", parts))
}
