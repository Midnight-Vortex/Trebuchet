//! The pop-out windows (`ConsolePopup`, `ConsolePanel.CreatePopupWindow`, `OnWindowClosing`): one window per popped
//! out console, 800 × 600 at least, titled with the label of the console. Which consoles are popped out is bit 31
//! of their filter in `UIConfig.ConsoleFilters`, so the windows open again with the next start. Closing a window
//! docks its console.

use super::view;
use crate::app::AppState;
use crate::theme::Palette;
use egui::{Frame, Margin, ViewportBuilder, ViewportClass, ViewportId};

/// Size of a pop-out window (`Width`, `Height`, `MinWidth`, `MinHeight` of `ConsolePopup`).
const SIZE: [f32; 2] = [800.0, 600.0];

/// The viewport of the window of an instance.
fn viewport_id(instance: usize) -> ViewportId {
    ViewportId::from_hash_of(("trebuchet-console-popup", instance))
}

/// Shows the window of every popped out console.
pub fn show_windows(ctx: &egui::Context, s: &mut AppState) {
    for instance in 0..s.console.consoles.len() {
        if !s.store.ui.instance_popup(instance) {
            continue;
        }
        let title = s.console.console(instance).map(|c| c.label(s.lang)).unwrap_or_default();
        let builder = ViewportBuilder::default()
            .with_title(title)
            .with_inner_size(SIZE)
            .with_min_inner_size(SIZE)
            .with_app_id("trebuchet");
        let dock = ctx.show_viewport_immediate(viewport_id(instance), builder, |ui, class| {
            let close = ui.input(|i| i.viewport().close_requested());
            let p = Palette::current(ui.ctx());
            let frame = Frame::new().fill(p.bg).inner_margin(Margin::symmetric(20, 16));
            let docked = if class == ViewportClass::EmbeddedWindow {
                // Without windows of their own (some backends) the console shows in a window inside the main one.
                view::popup_body(ui, s, instance)
            } else {
                egui::CentralPanel::default().frame(frame).show(ui, |ui| view::popup_body(ui, s, instance)).inner
            };
            docked || close
        });
        if dock {
            super::dock(s, instance);
        }
    }
}
