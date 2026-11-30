//! Setting fields of the forms (port of `Trebuchet/ViewModels/SettingFields/*` and `FieldRowControl`): a row with
//! the title (and the experiment mark or a link) on the left, the control and its description on the right, and a
//! reset button while the value differs from its default. Each field returns whether the value changed, so the
//! panel saves the profile right away, as the original does.

// The panels bind these fields as they are connected to the profiles (phase 5).
#![allow(dead_code)]

use crate::i18n::{Lang, LangExt};
use crate::theme::{self, Palette, tint};
use crate::widgets::{self, Kind, Tone};
use egui::{Align, CornerRadius, Frame, Layout, Margin, RichText, Sense, Stroke, Ui, vec2};
use egui_phosphor::regular as icon;
use std::time::Duration;

/// Title, description and flags of a field (`IValueField`).
#[derive(Clone, Copy)]
pub struct Field<'a> {
    pub title: &'a str,
    pub description: &'a str,
    /// Shown with an "experimental" mark (`SetExperiment`).
    pub experiment: bool,
    /// Opens a page with more help (`Hyperlink`).
    pub hyperlink: Option<&'a str>,
    pub enabled: bool,
}

impl<'a> Field<'a> {
    pub fn new(title: &'a str) -> Self {
        Self { title, description: "", experiment: false, hyperlink: None, enabled: true }
    }

    pub fn text(mut self, description: &'a str) -> Self {
        self.description = description;
        self
    }

    pub fn experiment(mut self, experiment: bool) -> Self {
        self.experiment = experiment;
        self
    }

    pub fn link(mut self, url: &'a str) -> Self {
        self.hyperlink = Some(url);
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

/// A card that holds a group of fields (the categories of the server and client settings).
pub fn section(ui: &mut Ui, glyph: &str, tone: Tone, title: &str, add: impl FnOnce(&mut Ui)) {
    let p = Palette::current(ui.ctx());
    widgets::card(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            widgets::icon_tile(ui, glyph, tone.color(p), 34.0);
            ui.label(RichText::new(title).font(theme::semibold(16.0)).color(p.text));
        });
        ui.add_space(6.0);
        ui.spacing_mut().item_spacing.y = 0.0;
        add(ui);
    });
    ui.add_space(14.0);
}

/// One row: title column, control, description, reset. Returns `(changed, reset clicked)` of the content.
fn row(ui: &mut Ui, lang: Lang, f: Field<'_>, is_default: bool, content: impl FnOnce(&mut Ui) -> bool) -> (bool, bool) {
    let p = Palette::current(ui.ctx());
    let mut changed = false;
    let mut reset = false;
    let narrow = ui.available_width() < 720.0;
    let title_width = if narrow { ui.available_width() } else { 250.0 };
    let top = ui.cursor().top();
    ui.add_space(10.0);
    let layout = if narrow { Layout::top_down(Align::Min) } else { Layout::left_to_right(Align::Min) };
    ui.with_layout(layout, |ui| {
        ui.allocate_ui_with_layout(vec2(title_width, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(title_width);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let color = if f.enabled { p.text } else { p.text_faint };
                ui.label(RichText::new(f.title).font(theme::semibold(13.5)).color(color));
                if f.experiment {
                    widgets::chip(ui, Tone::Purple, lang.t("Experimentell", "Experimental"));
                }
                if let Some(url) = f.hyperlink
                    && ui
                        .add(egui::Button::new(RichText::new(icon::ARROW_SQUARE_OUT).color(p.accent)).frame(false))
                        .on_hover_text(url)
                        .clicked()
                {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                }
            });
        });
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.horizontal(|ui| {
                let reserve = 36.0;
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width() - reserve, 0.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add_enabled_ui(f.enabled, |ui| {
                            changed = content(ui);
                        });
                    },
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !is_default && f.enabled {
                        reset = widgets::icon_button(
                            ui,
                            icon::ARROW_COUNTER_CLOCKWISE,
                            lang.t("Auf Standard zurücksetzen", "Reset to default"),
                        )
                        .clicked();
                    }
                });
            });
            if !f.description.is_empty() {
                ui.label(RichText::new(f.description).font(theme::regular(12.0)).color(p.text_muted));
            }
        });
    });
    ui.add_space(10.0);
    // A thin line between rows.
    let rect = ui.max_rect();
    let y = ui.cursor().top();
    if y > top {
        ui.painter().line_segment(
            [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
            Stroke::new(1.0, tint(p.border, 0.6)),
        );
    }
    (changed, reset)
}

fn finish<T: PartialEq + Clone>(value: &mut T, default: &T, (changed, reset): (bool, bool)) -> bool {
    if reset && value != default {
        *value = default.clone();
        return true;
    }
    changed
}

/// `ToggleField`.
pub fn toggle(ui: &mut Ui, lang: Lang, f: Field<'_>, value: &mut bool, default: bool) -> bool {
    let is_default = *value == default;
    let r = row(ui, lang, f, is_default, |ui| widgets::toggle(ui, value).changed());
    finish(value, &default, r)
}

/// `TextField`, `PasswordField`: a line of text; `password` hides it.
pub fn text(ui: &mut Ui, lang: Lang, f: Field<'_>, value: &mut String, default: &str, password: bool) -> bool {
    let is_default = value == default;
    let r = row(ui, lang, f, is_default, |ui| {
        let width = ui.available_width().min(420.0);
        ui.add(
            egui::TextEdit::singleline(value).password(password).desired_width(width).margin(Margin::symmetric(10, 7)),
        )
        .changed()
    });
    finish(value, &default.to_owned(), r)
}

/// `SecretField`: write-only (a stored token is never shown); `Some(new)` when a new value was entered.
pub fn secret(ui: &mut Ui, lang: Lang, f: Field<'_>, is_set: bool, input: &mut String) -> Option<String> {
    let p = Palette::current(ui.ctx());
    let mut entered = None;
    row(ui, lang, f, true, |ui| {
        let hint = if is_set {
            lang.t("Gespeichert, zum Ersetzen neu eingeben", "Saved, type to replace")
        } else {
            lang.t("Nicht gesetzt", "Not set")
        };
        let width = ui.available_width().min(340.0);
        ui.add(
            egui::TextEdit::singleline(input)
                .password(true)
                .hint_text(RichText::new(hint).color(p.text_faint))
                .desired_width(width)
                .margin(Margin::symmetric(10, 7)),
        );
        if widgets::button_enabled(
            ui,
            Kind::Secondary,
            Some(icon::KEY),
            lang.t("Speichern", "Save"),
            !input.trim().is_empty(),
        )
        .clicked()
        {
            entered = Some(std::mem::take(input).trim().to_owned());
        }
        if is_set {
            widgets::chip(ui, Tone::Success, lang.t("gesetzt", "set"));
        }
        false
    });
    entered
}

/// `MultiLineTextField`.
pub fn multiline(ui: &mut Ui, lang: Lang, f: Field<'_>, value: &mut String, default: &str) -> bool {
    let is_default = value == default;
    let r = row(ui, lang, f, is_default, |ui| {
        ui.add(
            egui::TextEdit::multiline(value)
                .desired_rows(3)
                .desired_width(f32::INFINITY)
                .margin(Margin::symmetric(10, 7)),
        )
        .changed()
    });
    finish(value, &default.to_owned(), r)
}

/// `IntField`: a number in a range.
pub fn int(ui: &mut Ui, lang: Lang, f: Field<'_>, value: &mut i64, min: i64, max: i64, default: i64) -> bool {
    let is_default = *value == default;
    let r =
        row(ui, lang, f, is_default, |ui| ui.add(egui::DragValue::new(value).range(min..=max).speed(1.0)).changed());
    finish(value, &default, r)
}

/// `IntSliderField`: a number on a slider with steps.
#[allow(clippy::too_many_arguments)]
pub fn int_slider(
    ui: &mut Ui,
    lang: Lang,
    f: Field<'_>,
    value: &mut i64,
    min: i64,
    max: i64,
    step: i64,
    default: i64,
) -> bool {
    let is_default = *value == default;
    let r = row(ui, lang, f, is_default, |ui| {
        let width = (ui.available_width() - 80.0).clamp(120.0, 320.0);
        let changed = widgets::slider(ui, value, min..=max, step as f64, width).changed();
        widgets::chip(ui, Tone::Neutral, &value.to_string());
        changed
    });
    finish(value, &default, r)
}

/// `FloatField`.
pub fn float(ui: &mut Ui, lang: Lang, f: Field<'_>, value: &mut f64, min: f64, max: f64, default: f64) -> bool {
    let is_default = (*value - default).abs() < f64::EPSILON;
    let r =
        row(ui, lang, f, is_default, |ui| ui.add(egui::DragValue::new(value).range(min..=max).speed(0.1)).changed());
    finish(value, &default, r)
}

/// `ComboBoxField`: one of the options (stored as its index, like the enums of the profiles).
pub fn combo(ui: &mut Ui, lang: Lang, f: Field<'_>, value: &mut usize, options: &[&str], default: usize) -> bool {
    let is_default = *value == default;
    let id = ui.id().with(("combo", f.title));
    let r = row(ui, lang, f, is_default, |ui| {
        let before = *value;
        egui::ComboBox::from_id_salt(id).width(260.0).selected_text(*options.get(*value).unwrap_or(&"–")).show_ui(
            ui,
            |ui| {
                for (i, o) in options.iter().enumerate() {
                    ui.selectable_value(value, i, *o);
                }
            },
        );
        before != *value
    });
    finish(value, &default, r)
}

/// `DurationField`: hours, minutes and seconds.
pub fn duration(ui: &mut Ui, lang: Lang, f: Field<'_>, value: &mut Duration, default: Duration) -> bool {
    let is_default = *value == default;
    let r = row(ui, lang, f, is_default, |ui| duration_editor(ui, value));
    finish(value, &default, r)
}

/// Hours, minutes and seconds of a duration, edited in place.
pub fn duration_editor(ui: &mut Ui, value: &mut Duration) -> bool {
    let total = value.as_secs();
    let (mut h, mut m, mut s) = (total / 3600, (total / 60) % 60, total % 60);
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        changed |= ui.add(egui::DragValue::new(&mut h).range(0..=999).suffix(" h")).changed();
        changed |= ui.add(egui::DragValue::new(&mut m).range(0..=59).suffix(" min")).changed();
        changed |= ui.add(egui::DragValue::new(&mut s).range(0..=59).suffix(" s")).changed();
    });
    if changed {
        *value = Duration::from_secs(h * 3600 + m * 60 + s);
    }
    changed
}

/// `DayTimeField`: a time of the day (HH:MM).
pub fn day_time(ui: &mut Ui, lang: Lang, f: Field<'_>, value: &mut Duration, default: Duration) -> bool {
    let is_default = *value == default;
    let r = row(ui, lang, f, is_default, |ui| time_editor(ui, value));
    finish(value, &default, r)
}

fn time_editor(ui: &mut Ui, value: &mut Duration) -> bool {
    let total = value.as_secs() % 86_400;
    let (mut h, mut m) = (total / 3600, (total / 60) % 60);
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        changed |=
            ui.add(egui::DragValue::new(&mut h).range(0..=23).custom_formatter(|v, _| format!("{v:02}"))).changed();
        ui.label(":");
        changed |=
            ui.add(egui::DragValue::new(&mut m).range(0..=59).custom_formatter(|v, _| format!("{v:02}"))).changed();
    });
    if changed {
        *value = Duration::from_secs(h * 3600 + m * 60);
    }
    changed
}

/// `TimeOfDayListField`: several times of the day (the daily restarts).
pub fn time_list(ui: &mut Ui, lang: Lang, f: Field<'_>, values: &mut Vec<Duration>, default: &[Duration]) -> bool {
    let is_default = values.as_slice() == default;
    let r = row(ui, lang, f, is_default, |ui| {
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            let mut remove = None;
            for (i, t) in values.iter_mut().enumerate() {
                Frame::new()
                    .fill(Palette::current(ui.ctx()).well)
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(6, 3))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            changed |= time_editor(ui, t);
                            if ui.add(egui::Button::new(icon::X).frame(false)).clicked() {
                                remove = Some(i);
                            }
                        });
                    });
            }
            if let Some(i) = remove {
                values.remove(i);
                changed = true;
            }
            if widgets::icon_button(ui, icon::PLUS, lang.t("Zeit hinzufügen", "Add a time")).clicked() {
                values.push(Duration::from_secs(12 * 3600));
                changed = true;
            }
        });
        changed
    });
    finish(values, &default.to_vec(), r)
}

/// `MapField`: a preset map or a custom map path (`maps.json`).
pub fn map(ui: &mut Ui, lang: Lang, f: Field<'_>, value: &mut String, presets: &[(&str, &str)], default: &str) -> bool {
    let is_default = value == default;
    let id = ui.id().with(("map", f.title));
    let r = row(ui, lang, f, is_default, |ui| {
        let before = value.clone();
        let current = presets.iter().find(|(_, path)| *path == value.as_str()).map(|(n, _)| *n);
        let custom = lang.t("Eigener Pfad", "Custom path");
        egui::ComboBox::from_id_salt(id).width(220.0).selected_text(current.unwrap_or(custom)).show_ui(ui, |ui| {
            for (name, path) in presets {
                if ui.selectable_label(value == path, *name).clicked() {
                    *value = (*path).to_owned();
                }
            }
        });
        if current.is_none() {
            ui.add(egui::TextEdit::singleline(value).desired_width(260.0).font(egui::FontId::monospace(12.5)));
        }
        before != *value
    });
    finish(value, &default.to_owned(), r)
}

/// A row with a control of its own (title, description and reset like the other fields). Returns
/// `(changed, reset clicked)`.
pub fn custom(
    ui: &mut Ui,
    lang: Lang,
    f: Field<'_>,
    is_default: bool,
    content: impl FnOnce(&mut Ui) -> bool,
) -> (bool, bool) {
    row(ui, lang, f, is_default, content)
}

/// `FileField`: a file, typed or picked (`filter`: name and extensions of the picker).
pub fn file(ui: &mut Ui, lang: Lang, f: Field<'_>, value: &mut String, default: &str, filter: (&str, &[&str])) -> bool {
    let is_default = value == default;
    let r = row(ui, lang, f, is_default, |ui| {
        let mut changed = ui
            .add(
                egui::TextEdit::singleline(value)
                    .desired_width((ui.available_width() - 120.0).max(160.0))
                    .font(egui::FontId::monospace(12.5))
                    .margin(Margin::symmetric(10, 7)),
            )
            .changed();
        if widgets::button(ui, Kind::Secondary, Some(icon::FOLDER_OPEN), lang.t("Wählen", "Browse")).clicked()
            && let Some(file) = rfd::FileDialog::new().add_filter(filter.0, filter.1).pick_file()
        {
            *value = file.display().to_string();
            changed = true;
        }
        changed
    });
    finish(value, &default.to_owned(), r)
}

/// `DirectoryField`: a folder, typed or picked.
pub fn directory(ui: &mut Ui, lang: Lang, f: Field<'_>, value: &mut String, default: &str) -> bool {
    let is_default = value == default;
    let r = row(ui, lang, f, is_default, |ui| {
        let mut changed = ui
            .add(
                egui::TextEdit::singleline(value)
                    .desired_width((ui.available_width() - 120.0).max(160.0))
                    .font(egui::FontId::monospace(12.5))
                    .margin(Margin::symmetric(10, 7)),
            )
            .changed();
        if widgets::button(ui, Kind::Secondary, Some(icon::FOLDER_OPEN), lang.t("Wählen", "Browse")).clicked()
            && let Some(dir) = rfd::FileDialog::new().pick_folder()
        {
            *value = dir.display().to_string();
            changed = true;
        }
        changed
    });
    finish(value, &default.to_owned(), r)
}

/// `CPUAffinityField`: one switch per logical processor; all on is the default (`0xffffffffffff` in the profiles).
pub fn cpu_affinity(ui: &mut Ui, lang: Lang, f: Field<'_>, mask: &mut u64, processors: usize, default: u64) -> bool {
    let processors = processors.clamp(1, 64);
    let all = if processors >= 64 { u64::MAX } else { (1u64 << processors) - 1 };
    let is_default = (*mask & all) == (default & all);
    let r = row(ui, lang, f, is_default, |ui| {
        let p = Palette::current(ui.ctx());
        let mut changed = false;
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                if widgets::button(ui, Kind::Ghost, None, lang.t("Alle", "All")).clicked() {
                    *mask |= all;
                    changed = true;
                }
                if widgets::button(ui, Kind::Ghost, None, lang.t("Keine", "None")).clicked() {
                    *mask &= !all;
                    changed = true;
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                for cpu in 0..processors {
                    let bit = 1u64 << cpu;
                    let on = *mask & bit != 0;
                    let (rect, response) = ui.allocate_exact_size(vec2(30.0, 26.0), Sense::click());
                    ui.painter().rect(
                        rect,
                        CornerRadius::same(6),
                        if on { tint(p.accent, 0.85) } else { p.well },
                        Stroke::new(1.0, if on { p.accent } else { p.border }),
                        egui::StrokeKind::Inside,
                    );
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        cpu.to_string(),
                        theme::semibold(11.0),
                        if on { p.on_accent } else { p.text_muted },
                    );
                    if response.clicked() {
                        *mask ^= bit;
                        changed = true;
                    }
                }
            });
        });
        changed
    });
    finish(mask, &default, r)
}

/// `RestartWarningsField`: warnings before a restart, each a time before and a message.
pub fn restart_warnings(
    ui: &mut Ui,
    lang: Lang,
    f: Field<'_>,
    warnings: &mut Vec<(Duration, String)>,
    default: &[(Duration, String)],
) -> bool {
    let is_default = warnings.as_slice() == default;
    let r = row(ui, lang, f, is_default, |ui| {
        let mut changed = false;
        ui.vertical(|ui| {
            let mut remove = None;
            for (i, (before, message)) in warnings.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    changed |= duration_editor(ui, before);
                    changed |= ui
                        .add(
                            egui::TextEdit::singleline(message).desired_width((ui.available_width() - 40.0).max(120.0)),
                        )
                        .changed();
                    if widgets::icon_button(ui, icon::TRASH, lang.t("Entfernen", "Remove")).clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                warnings.remove(i);
                changed = true;
            }
            if widgets::button(ui, Kind::Ghost, Some(icon::PLUS), lang.t("Warnung hinzufügen", "Add a warning"))
                .clicked()
            {
                warnings.push((Duration::from_secs(60), String::new()));
                changed = true;
            }
        });
        changed
    });
    finish(warnings, &default.to_vec(), r)
}

/// `ActionButtonField`: a button with the state of its last run; stays usable after a failure.
pub fn action(ui: &mut Ui, lang: Lang, f: Field<'_>, label: &str, status: Option<(Tone, &str)>) -> bool {
    let mut clicked = false;
    row(ui, lang, f, true, |ui| {
        clicked = widgets::button(ui, Kind::Secondary, Some(icon::LIGHTNING), label).clicked();
        if let Some((tone, text)) = status {
            widgets::pill(ui, tone, text, false);
        }
        false
    });
    clicked
}

/// A title inside a section (`TitleField`).
pub fn title(ui: &mut Ui, text: &str) {
    ui.add_space(14.0);
    widgets::caps(ui, text);
    ui.add_space(2.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_restores_the_default() {
        let mut value = 5i64;
        assert!(finish(&mut value, &3, (false, true)));
        assert_eq!(value, 3);
        assert!(!finish(&mut value, &3, (false, true)), "nothing to reset");
        assert!(finish(&mut value, &3, (true, false)), "a change is reported");
    }
}
