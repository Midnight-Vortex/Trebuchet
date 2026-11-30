//! The workshop search (`WorkshopSearch` window, `WorkshopSearchViewModel`, `WorkshopSearchResult`): searches the
//! Steam workshop of the game (20 per page, the excluded tag of the edition), and adds a mod to the selected mod list
//! after checking that it fits the edition (`ModListViewModel.Add`). It is a window inside Trebuchet that stays open
//! while other panels show.

use crate::app::{AppEvent, AppState};
use crate::i18n::{Lang, LangExt};
use crate::theme::{self, Palette};
use crate::widgets::{self, Kind, Tone};
use egui::{RichText, Ui, vec2};
use egui_phosphor::regular as icon;
use trebuchet_steam::{WorkshopSearchPage, WorkshopSearchRequest, WorkshopSearchResult};

/// What the window keeps between frames.
#[derive(Default)]
pub struct WorkshopView {
    pub open: bool,
    search: String,
    page: u32,
    max_page: u32,
    loading: bool,
    results: Vec<WorkshopSearchResult>,
    /// The search did not get an answer.
    failed: bool,
}

impl WorkshopView {
    /// A page arrived (`None`: Steam did not answer).
    pub fn page_loaded(&mut self, page: Option<WorkshopSearchPage>) {
        self.loading = false;
        match page {
            Some(page) => {
                self.failed = false;
                self.page = page.page;
                self.max_page = page.max_page.max(1);
                self.results = page.results;
            }
            None => {
                self.failed = true;
                self.results.clear();
            }
        }
    }
}

/// Opens the window (and searches the first page the first time).
pub fn open(s: &mut AppState) {
    s.workshop.open = true;
    if s.workshop.page == 0 {
        search(s, 1);
    }
}

fn search(s: &mut AppState, page: u32) {
    let Some(steam) = s.steam.clone() else { return };
    s.workshop.loading = true;
    s.workshop.page = page.max(1);
    let request = WorkshopSearchRequest::for_edition(s.edition, s.workshop.search.trim(), page.max(1));
    s.spawn(move |_, events| async move {
        let page = steam.query_workshop_search(&request).await;
        let _ = events.send(AppEvent::WorkshopPage(page));
    });
}

/// Draws the window when it is open (once per frame, after the panels).
pub fn show(ctx: &egui::Context, s: &mut AppState) {
    if !s.workshop.open {
        return;
    }
    let l = s.lang;
    let p = Palette::current(ctx);
    let mut open = true;
    egui::Window::new(format!("{}  {}", icon::STEAM_LOGO, l.tr("WorkshopSteam")))
        .open(&mut open)
        .default_size(vec2(760.0, 620.0))
        .min_width(520.0)
        .collapsible(false)
        .frame(egui::Frame::window(&ctx.style_of(ctx.theme())).fill(p.surface).inner_margin(16))
        .show(ctx, |ui| body(ui, s));
    s.workshop.open = open;
}

fn body(ui: &mut Ui, s: &mut AppState) {
    let l = s.lang;
    let p = Palette::current(ui.ctx());
    if s.steam.is_none() {
        ui.label(RichText::new(l.t("Steam ist nicht verfügbar.", "Steam is not available.")).color(p.text_muted));
        return;
    }
    ui.horizontal(|ui| {
        let edit =
            widgets::search_field(ui, &mut s.workshop.search, l.t("Im Workshop suchen", "Search the workshop"), 360.0);
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if widgets::button(ui, Kind::Primary, Some(icon::MAGNIFYING_GLASS), l.t("Suchen", "Search")).clicked() || enter
        {
            search(s, 1);
        }
        if s.workshop.loading {
            ui.spinner();
        }
    });
    ui.add_space(10.0);
    if s.workshop.failed {
        widgets::pill(ui, Tone::Danger, l.t("Steam hat nicht geantwortet.", "Steam did not answer."), false);
    } else if s.workshop.results.is_empty() && !s.workshop.loading {
        ui.label(RichText::new(l.tr("NoResultFound")).color(p.text_muted));
    }
    let in_list: std::collections::HashSet<u64> = s
        .mod_lists
        .profile
        .as_ref()
        .map(|x| x.modlist.iter().filter_map(|e| trebuchet_data::modlist::try_parse_mod_id(e)).collect())
        .unwrap_or_default();
    let mut add = None;
    egui::ScrollArea::vertical().max_height(ui.available_height() - 44.0).auto_shrink([false, false]).show(ui, |ui| {
        for result in &s.workshop.results {
            if result_row(ui, l, result, in_list.contains(&result.published_file_id), &s.thumbs) {
                add = Some(result.clone());
            }
            ui.add_space(6.0);
        }
    });
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        let (page, max) = (s.workshop.page.max(1), s.workshop.max_page.max(1));
        if widgets::button_enabled(ui, Kind::Secondary, Some(icon::CARET_LEFT), "", page > 1 && !s.workshop.loading)
            .clicked()
        {
            search(s, page - 1);
        }
        ui.label(RichText::new(format!("{page} / {max}")).font(theme::semibold(13.0)).color(p.text));
        if widgets::button_enabled(ui, Kind::Secondary, Some(icon::CARET_RIGHT), "", page < max && !s.workshop.loading)
            .clicked()
        {
            search(s, page + 1);
        }
    });
    if let Some(result) = add {
        add_mod(s, result);
    }
}

/// One result (`WorkshopSearchResult` template): picture, title, numbers, description and the add button.
fn result_row(
    ui: &mut Ui,
    l: Lang,
    result: &WorkshopSearchResult,
    in_list: bool,
    thumbs: &crate::thumbs::Thumbs,
) -> bool {
    let p = Palette::current(ui.ctx());
    let mut add = false;
    widgets::card(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            match thumbs.get(ui.ctx(), &result.preview_url) {
                Some(texture) => widgets::mod_picture(ui, &texture, 56.0),
                None => widgets::mod_thumb(ui, result.published_file_id, &result.title, 56.0),
            };
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.add(
                    egui::Label::new(RichText::new(&result.title).font(theme::semibold(14.5)).color(p.text)).truncate(),
                );
                let votes = result.votes_up + result.votes_down;
                let rating = if votes > 0 {
                    format!("{:.0} %", 100.0 * result.votes_up as f64 / votes as f64)
                } else {
                    "–".into()
                };
                ui.label(
                    RichText::new(format!(
                        "{} {}  ·  {} {}  ·  {}  ·  ID {}",
                        icon::USERS,
                        result.subscriptions,
                        icon::THUMBS_UP,
                        rating,
                        l.size(result.size),
                        result.published_file_id
                    ))
                    .font(theme::regular(12.0))
                    .color(p.text_muted),
                );
                if !result.short_description.is_empty() {
                    ui.add(
                        egui::Label::new(
                            RichText::new(result.short_description.replace(['\r', '\n'], " "))
                                .font(theme::regular(12.0))
                                .color(p.text_faint),
                        )
                        .truncate(),
                    );
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if in_list {
                    widgets::pill(ui, Tone::Success, l.t("In der Liste", "In the list"), false);
                } else if widgets::button(ui, Kind::Secondary, Some(icon::PLUS), l.tr("Add")).clicked() {
                    add = true;
                }
                if widgets::icon_button(ui, icon::ARROW_SQUARE_OUT, l.tr("OpenWorkshopPage")).clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(trebuchet_steam::webapi::workshop_page_url(
                        result.published_file_id,
                    )));
                }
            });
        });
    });
    add
}

/// `ModListViewModel.Add(WorkshopSearchResult)`: the details are asked again (the search may lack the tags), a mod
/// for another edition is refused, otherwise it joins the selected mod list.
fn add_mod(s: &AppState, result: WorkshopSearchResult) {
    let (Some(steam), true) = (s.steam.clone(), s.mod_lists.profile.is_some()) else { return };
    let l = s.lang;
    let edition = s.edition;
    s.spawn(move |dialogs, events| async move {
        let details = steam.request_mod_details(&[result.published_file_id], false).await;
        let published = details.into_iter().next();
        let tags =
            published.as_ref().filter(|d| !d.tags.is_empty()).map_or_else(|| result.tags.clone(), |d| d.tags.clone());
        let app_id = published.as_ref().map_or(result.app_id, |d| d.consumer_app_id);
        let title = published.as_ref().map_or_else(|| result.title.clone(), |d| d.title.clone());
        if !trebuchet_core::workshop::is_mod_compatible(edition, &tags, app_id, Some(&title)) {
            let text = l.tf("ErrorModWrongEdition", &[&title, &edition.display_name()]);
            dialogs.error(l.tr("WorkshopSteam"), text).await;
            return;
        }
        tracing::info!("Adding mod {} from workshop", result.published_file_id);
        if let Some(published) = published {
            let _ = events.send(AppEvent::ModDetails(vec![published]));
        }
        let _ = events.send(AppEvent::ModAdd(result.published_file_id));
    });
}
