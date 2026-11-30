//! The window frame of Trebuchet, drawn by the app itself (as the original did with its `WindowTitlebar`):
//! window buttons in the top right corner, the header areas move the window, a double click maximizes,
//! the edges resize it. `--native-frame` falls back to the frame of the system.

use crate::theme::{Palette, tint};
use crate::widgets::sid;
use egui::{
    Align2, Color32, CursorIcon, FontId, PointerButton, Rect, ResizeDirection, Response, Sense, Stroke, StrokeKind, Ui,
    ViewportCommand, pos2, vec2,
};
use egui_phosphor::regular as icon;

/// Height of the strip that holds the window buttons.
pub const CONTROLS_HEIGHT: f32 = 34.0;
const BUTTON_WIDTH: f32 = 46.0;
/// Width of the resize edges.
const EDGE: f32 = 5.0;
const CORNER: f32 = 12.0;

pub fn is_maximized(ui: &Ui) -> bool {
    ui.input(|i| i.viewport().maximized.unwrap_or(false))
}

/// Turns an area into a title bar: drag moves the window, a double click maximizes or restores it.
/// Call it before the widgets of the area, so they keep their own clicks.
pub fn drag_area(ui: &mut Ui, rect: Rect, id: &str) -> Response {
    let response = ui.interact(rect, sid(("drag", id)), Sense::click_and_drag());
    if response.drag_started_by(PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }
    if response.double_clicked() {
        let maximized = is_maximized(ui);
        ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!maximized));
    }
    response
}

/// Minimize, maximize/restore and close in the top right corner of `window`.
pub fn controls(ui: &mut Ui, window: Rect, labels: [&str; 4]) {
    let p = Palette::current(ui.ctx());
    let maximized = is_maximized(ui);
    let buttons = [
        (icon::MINUS, labels[0], ViewportCommand::Minimized(true), false),
        if maximized {
            (icon::COPY, labels[2], ViewportCommand::Maximized(false), false)
        } else {
            (icon::SQUARE, labels[1], ViewportCommand::Maximized(true), false)
        },
        (icon::X, labels[3], ViewportCommand::Close, true),
    ];
    for (i, (glyph, label, command, close)) in buttons.into_iter().enumerate() {
        let x = window.right() - BUTTON_WIDTH * (3 - i) as f32;
        let rect = Rect::from_min_size(pos2(x, window.top()), vec2(BUTTON_WIDTH, CONTROLS_HEIGHT));
        let response = ui.interact(rect, sid(("window-button", i)), Sense::click());
        let hovered = response.hovered();
        let pressed = response.is_pointer_button_down_on();
        let (fill, fg) = match (close, hovered, pressed) {
            (true, true, false) => (Color32::from_rgb(0xC4, 0x2B, 0x1C), Color32::WHITE),
            (true, true, true) => (Color32::from_rgb(0xA3, 0x23, 0x17), Color32::WHITE),
            (false, true, false) => (tint(p.raised, 0.95), p.text),
            (false, true, true) => (p.border_strong, p.text),
            _ => (Color32::TRANSPARENT, p.text_muted),
        };
        ui.painter().rect_filled(rect, 0.0, fill);
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, glyph, FontId::proportional(14.0), fg);
        if response.on_hover_text(label).clicked() {
            ui.ctx().send_viewport_cmd(command);
        }
    }
}

/// Edges and corners that resize the window, and a thin outline. Call it last, so the edges win.
pub fn edges(ui: &mut Ui, window: Rect) {
    if is_maximized(ui) {
        return;
    }
    let p = Palette::current(ui.ctx());
    ui.painter().rect_stroke(window, 0.0, Stroke::new(1.0, p.border_strong), StrokeKind::Inside);

    let (l, r, t, b) = (window.left(), window.right(), window.top(), window.bottom());
    let zones = [
        (
            Rect::from_min_max(pos2(l, t + CORNER), pos2(l + EDGE, b - CORNER)),
            ResizeDirection::West,
            CursorIcon::ResizeHorizontal,
        ),
        (
            Rect::from_min_max(pos2(r - EDGE, t + CORNER), pos2(r, b - CORNER)),
            ResizeDirection::East,
            CursorIcon::ResizeHorizontal,
        ),
        (
            Rect::from_min_max(pos2(l + CORNER, t), pos2(r - CORNER, t + EDGE)),
            ResizeDirection::North,
            CursorIcon::ResizeVertical,
        ),
        (
            Rect::from_min_max(pos2(l + CORNER, b - EDGE), pos2(r - CORNER, b)),
            ResizeDirection::South,
            CursorIcon::ResizeVertical,
        ),
        (Rect::from_min_size(pos2(l, t), vec2(CORNER, CORNER)), ResizeDirection::NorthWest, CursorIcon::ResizeNwSe),
        (
            Rect::from_min_size(pos2(r - CORNER, t), vec2(CORNER, CORNER)),
            ResizeDirection::NorthEast,
            CursorIcon::ResizeNeSw,
        ),
        (
            Rect::from_min_size(pos2(l, b - CORNER), vec2(CORNER, CORNER)),
            ResizeDirection::SouthWest,
            CursorIcon::ResizeNeSw,
        ),
        (
            Rect::from_min_size(pos2(r - CORNER, b - CORNER), vec2(CORNER, CORNER)),
            ResizeDirection::SouthEast,
            CursorIcon::ResizeNwSe,
        ),
    ];
    for (i, (rect, direction, cursor)) in zones.into_iter().enumerate() {
        let response = ui.interact(rect, sid(("resize", i)), Sense::drag());
        if response.hovered() || response.dragged() {
            ui.ctx().set_cursor_icon(cursor);
        }
        if response.drag_started_by(PointerButton::Primary) {
            ui.ctx().send_viewport_cmd(ViewportCommand::BeginResize(direction));
        }
    }
}
