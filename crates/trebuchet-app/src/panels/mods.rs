//! Mods: the mod list editor (`ModListPanel`, `ModListViewModel` of the original). Sorting and searching only
//! change the view, never the load order; reordering by drag is only possible without them, as in the original.

use crate::app::AppState;
use crate::demo::{self, Mod, ModStatus};
use crate::i18n::{Lang, LangExt};
use crate::theme::{self, Palette, tint};
use crate::widgets::{self, Kind, Tone, button, chip, icon_button, search_field, segmented};
use egui::{Align, CornerRadius, Frame, Layout, Margin, Rect, RichText, Sense, Stroke, Ui, UiBuilder, pos2, vec2};
use egui_phosphor::regular as icon;

fn status_of(l: Lang, s: ModStatus) -> (Tone, String) {
    match s {
        ModStatus::UpToDate => (Tone::Success, l.t("Aktuell", "Up to date").into()),
        ModStatus::Update => (Tone::Warning, l.t("Update verfügbar", "Update available").into()),
        ModStatus::Missing => (Tone::Danger, l.t("Fehlt", "Missing").into()),
        ModStatus::Corrupted => (Tone::Purple, l.t("Beschädigt", "Corrupted").into()),
        ModStatus::Downloading(v) => (Tone::Accent, format!("{} {:.0} %", l.t("Lädt", "Downloading"), v * 100.0)),
    }
}

pub fn show(ui: &mut Ui, s: &mut AppState) {
    let l = s.lang;
    let p = Palette::current(ui.ctx());

    // Toolbar: list, file menu, search, sort, actions.
    ui.horizontal(|ui| {
        let lists = s.demo.modlists.clone();
        super::dashboard::combo(ui, "modlist", &lists, &mut s.mods.list, 220.0, true);
        ui.add_space(2.0);
        icon_button(ui, icon::PLUS, l.t("Neue Liste", "New list"));
        icon_button(ui, icon::FILE_ARROW_DOWN, l.t("Importieren", "Import"));
        icon_button(ui, icon::FILE_ARROW_UP, l.t("Exportieren", "Export"));
        icon_button(ui, icon::NOTE_PENCIL, l.t("Als Text bearbeiten", "Edit as text"));
        icon_button(
            ui,
            icon::FILE_MAGNIFYING_GLASS,
            l.t("Liste aus Mod-Mismatch im Spiel-Log", "List from the mod mismatch in the game log"),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let updates =
                s.demo.count(|m| matches!(m.status, ModStatus::Update | ModStatus::Missing | ModStatus::Corrupted));
            let label = match l {
                Lang::De => format!("Aktualisieren ({updates})"),
                Lang::En | Lang::Fr => format!("Update ({updates})"),
            };
            button(ui, Kind::Primary, Some(icon::DOWNLOAD_SIMPLE), &label);
            button(ui, Kind::Secondary, Some(icon::ARROW_CLOCKWISE), l.t("Neu laden", "Refresh"));
            button(ui, Kind::Secondary, Some(icon::STEAM_LOGO), l.t("Workshop", "Workshop"));
        });
    });
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        search_field(
            ui,
            &mut s.mods.search,
            l.t("Suchen (Regex) nach Name, ID oder Pfad", "Search (regex) by name, ID or path"),
            340.0,
        );
        ui.add_space(6.0);
        let options = [
            (icon::LIST_BULLETS, l.t("Reihenfolge", "Load order")),
            ("", l.t("Name", "Name")),
            ("", l.t("Größe", "Size")),
            ("", l.t("Aktualisiert", "Updated")),
        ];
        segmented(ui, "mod-sort", &options, &mut s.mods.sort);
    });
    ui.add_space(12.0);

    // Totals.
    let total: u64 = s.demo.mods.iter().map(|m| m.size).sum();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        chip(ui, Tone::Neutral, &format!("{} Mods", s.demo.mods.len()));
        chip(ui, Tone::Neutral, &l.size(total));
        let n = s.demo.count(|m| m.status == ModStatus::Update);
        chip(ui, Tone::Warning, &format!("{n} {}", l.t("Updates", "updates")));
        let n = s.demo.count(|m| m.status == ModStatus::Missing);
        chip(ui, Tone::Danger, &format!("{n} {}", l.t("fehlt", "missing")));
        let n = s.demo.count(|m| m.status == ModStatus::Corrupted);
        chip(ui, Tone::Purple, &format!("{n} {}", l.t("beschädigt", "corrupted")));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let hint = if s.mods.sort == 0 && s.mods.search.is_empty() {
                l.t("Ziehen ändert die Ladereihenfolge", "Drag to change the load order")
            } else {
                l.t("Ansicht sortiert/gefiltert: Ladereihenfolge bleibt", "View sorted/filtered: load order is kept")
            };
            ui.label(RichText::new(format!("{}  {hint}", icon::INFO)).font(theme::regular(12.0)).color(p.text_faint));
        });
    });
    ui.add_space(10.0);

    // The list.
    let mut order: Vec<usize> = (0..s.demo.mods.len()).collect();
    let needle = s.mods.search.to_lowercase();
    if !needle.is_empty() {
        order.retain(|&i| {
            let m = &s.demo.mods[i];
            m.title.to_lowercase().contains(&needle) || m.id.to_string().contains(&needle)
        });
    }
    match s.mods.sort {
        1 => order.sort_by_key(|&i| s.demo.mods[i].title.to_lowercase()),
        2 => order.sort_by_key(|&i| std::cmp::Reverse(s.demo.mods[i].size)),
        3 => order.sort_by_key(|&i| s.demo.mods[i].updated_days),
        _ => {}
    }

    Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(6))
        .shadow(p.card_shadow)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            if order.is_empty() {
                widgets::empty_state(
                    ui,
                    icon::MAGNIFYING_GLASS,
                    l.t("Nichts gefunden", "Nothing found"),
                    l.t("Kein Mod passt zur Suche.", "No mod matches the search."),
                    &[],
                );
            }
            let last = order.len().saturating_sub(1);
            for (row, &i) in order.iter().enumerate() {
                let m = s.demo.mods[i].clone();
                mod_row(ui, l, i, &m, row == last);
            }
        });
}

fn mod_row(ui: &mut Ui, l: Lang, index: usize, m: &Mod, last: bool) {
    let p = Palette::current(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 66.0), Sense::hover());
    let hovered = response.hovered() || ui.rect_contains_pointer(rect);
    let (tone, status) = status_of(l, m.status);
    let color = tone.color(p);
    let painter = ui.painter();
    if hovered {
        painter.rect_filled(rect, CornerRadius::same(10), tint(p.raised, if p.dark { 0.9 } else { 1.0 }));
    }
    let edge =
        Rect::from_min_max(pos2(rect.left() + 4.0, rect.top() + 14.0), pos2(rect.left() + 7.0, rect.bottom() - 14.0));
    painter.rect_filled(edge, CornerRadius::same(2), color);
    if !last {
        painter.line_segment(
            [pos2(rect.left() + 64.0, rect.bottom()), pos2(rect.right() - 12.0, rect.bottom())],
            Stroke::new(1.0, p.border),
        );
    }

    let inner = rect.shrink2(vec2(14.0, 0.0));
    ui.scope_builder(UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)), |ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        ui.label(RichText::new(icon::DOTS_SIX_VERTICAL).size(16.0).color(if hovered {
            p.text_muted
        } else {
            p.text_faint
        }))
        .on_hover_text(l.t("Ziehen zum Sortieren", "Drag to reorder"));
        ui.label(RichText::new(format!("{:02}", index + 1)).font(theme::semibold(12.0)).color(p.text_faint));
        widgets::mod_thumb(ui, m.id, m.title, 42.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.label(RichText::new(m.title).font(theme::semibold(14.0)).color(p.text));
                if m.enhanced {
                    chip(ui, Tone::Info, "Enhanced");
                } else {
                    chip(ui, Tone::Neutral, "legacy");
                }
            });
            if let ModStatus::Downloading(v) = m.status {
                ui.horizontal(|ui| {
                    widgets::progress(ui, v, p.accent, 220.0);
                    ui.label(RichText::new("steamroom · 21,3 MB/s").font(theme::regular(11.5)).color(p.text_faint));
                });
            } else {
                ui.label(
                    RichText::new(format!(
                        "ID {}  ·  {} {}",
                        m.id,
                        l.t("aktualisiert", "updated"),
                        demo::ago(l, m.updated_days)
                    ))
                    .font(theme::regular(12.0))
                    .color(p.text_muted),
                );
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if hovered {
                icon_button(ui, icon::TRASH, l.t("Aus der Liste entfernen", "Remove from list"));
                icon_button(ui, icon::ARROW_SQUARE_OUT, l.t("Workshop-Seite öffnen", "Open workshop page"));
                if matches!(m.status, ModStatus::Update | ModStatus::Missing | ModStatus::Corrupted) {
                    icon_button(ui, icon::DOWNLOAD_SIMPLE, l.t("Aktualisieren", "Update"));
                }
            }
            ui.add_space(8.0);
            let (pill_rect, _) = ui.allocate_exact_size(vec2(150.0, 24.0), Sense::hover());
            // A child that does not move the cursor: sizes stay aligned whatever the width of the pill.
            let mut pill_ui =
                ui.new_child(UiBuilder::new().max_rect(pill_rect).layout(Layout::right_to_left(Align::Center)));
            widgets::pill(&mut pill_ui, tone, &status, matches!(m.status, ModStatus::Downloading(_)));
            ui.add_space(12.0);
            ui.label(RichText::new(l.size(m.size)).font(theme::regular(12.5)).color(p.text_muted));
        });
    });
}
