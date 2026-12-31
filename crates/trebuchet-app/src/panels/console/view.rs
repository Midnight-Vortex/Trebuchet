//! The console panel and the console body (`ConsolePanel.axaml`, `MixedConsoleView.axaml`,
//! `MixedConsolePopedOutView.axaml`): server selector with state, tabs, source filters, the log in Hack, the INI
//! editor and the send box with the RCon method.

use super::buffer::{LineStyle, LogBuffer, LogLine};
use super::ini::{IniFile, IniStyle, highlight};
use super::instance::{COMMAND_LIMIT, InstanceConsole, LogTab, Tab};
use crate::app::AppState;
use crate::i18n::LangExt;
use crate::store::File;
use crate::theme::{self, Palette, tint};
use crate::widgets::{self, Kind, Tone, button_enabled, icon_button, segmented};
use egui::text::{CCursor, CCursorRange, LayoutJob};
use egui::{
    Align, Align2, Color32, CornerRadius, FontId, Frame, Key, KeyboardShortcut, Layout, Margin, Modifiers, Rect,
    RichText, ScrollArea, Sense, Stroke, TextFormat, Ui, vec2,
};
use egui_phosphor::regular as icon;
use trebuchet_data::ui_config::ConsoleLogSource;
use trebuchet_launcher::ProcessState;

/// Font size of the log and the INI editor (Hack).
const LOG_FONT_SIZE: f32 = 12.5;
/// Space between two log lines.
const LINE_GAP: f32 = 5.0;
/// Width of the category column, in characters.
const CATEGORY_WIDTH: usize = 15;
/// Height of the send box with the gap above it, until it was measured (see `body`).
const SEND_BOX_HEIGHT: f32 = 70.0;
/// The log never gets lower than this (a low window scrolls the panel instead).
const MIN_LOG_HEIGHT: f32 = 180.0;
/// Selector, state and log controls fit in one row from this width on.
const HEADER_WIDTH: f32 = 900.0;
/// Bottom margin of the panel in the main window (that of the page).
const PANEL_BOTTOM: f32 = crate::app::PAGE_MARGIN_BOTTOM as f32;

/// The Server Consoles panel.
pub fn show(ui: &mut Ui, s: &mut AppState) {
    super::background(ui.ctx(), s);
    let instance = s.console.selected.min(s.console.consoles.len().saturating_sub(1));
    s.console.selected = instance;
    let popped = s.store.ui.instance_popup(instance);
    let l = s.lang;

    // In a narrow window the state gets a row of its own instead of lying under the switch.
    let beside = ui.available_width() >= HEADER_WIDTH;
    ui.horizontal(|ui| {
        selector(ui, s, instance);
        if beside {
            state(ui, s, instance);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if !popped {
                if icon_button(ui, icon::ARROWS_OUT_SIMPLE, l.tr("Undock")).clicked() {
                    super::pop_out(s, instance);
                }
                log_controls(ui, s, instance);
            }
        });
    });
    if !beside {
        ui.horizontal(|ui| state(ui, s, instance));
    }
    ui.add_space(12.0);
    if s.store.ui.instance_popup(instance) {
        docked_placeholder(ui, s, instance);
    } else {
        body(ui, s, instance, s.page_bottom - PANEL_BOTTOM);
    }
}

/// The content of a pop-out window; true when the user docks the console.
pub fn popup_body(ui: &mut Ui, s: &mut AppState, instance: usize) -> bool {
    let l = s.lang;
    let mut dock = false;
    // The window does not scroll: the console ends where its area does.
    let end = ui.max_rect().bottom();
    ui.horizontal(|ui| {
        state(ui, s, instance);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            dock = icon_button(ui, icon::ARROWS_IN_SIMPLE, l.tr("Dock")).clicked();
            log_controls(ui, s, instance);
        });
    });
    ui.add_space(12.0);
    body(ui, s, instance, end);
    dock
}

/// The server selector (`ConsoleSelector`): the instance and its server in the box, the labels of the original in
/// the list.
fn selector(ui: &mut Ui, s: &mut AppState, instance: usize) {
    let l = s.lang;
    let short = |c: &InstanceConsole| format!("{} {} · {}", l.tr("Instance"), c.instance, c.title(l));
    let Some(current) = s.console.console(instance) else { return };
    let selected_text = short(current);
    let full = current.label(l);
    let mut chosen = None;
    egui::ComboBox::from_id_salt("console-server")
        .width(300.0)
        .selected_text(RichText::new(selected_text).font(theme::regular(13.5)))
        .show_ui(ui, |ui| {
            for console in &s.console.consoles {
                let item = ui.selectable_label(console.instance == instance, console.label(l));
                if item.clicked() {
                    chosen = Some(console.instance);
                }
            }
        })
        .response
        .on_hover_text(full);
    if let Some(chosen) = chosen {
        s.console.select(chosen, l);
    }
}

/// State of the server: a pill, then PID and RCon, or the offline log.
fn state(ui: &mut Ui, s: &AppState, instance: usize) {
    let p = Palette::current(ui.ctx());
    let l = s.lang;
    let Some(console) = s.console.console(instance) else { return };
    let detail = match &console.process {
        Some(process) => {
            let tone = match process.state {
                ProcessState::Online => Tone::Success,
                ProcessState::New | ProcessState::Running | ProcessState::Stopping => Tone::Warning,
                ProcessState::Crashed | ProcessState::Failed => Tone::Danger,
                ProcessState::Stopped => Tone::Neutral,
            };
            let mut text = console.state_text(l).unwrap_or_default();
            if console.can_send() {
                text.push_str(" · RCon");
            }
            let busy = matches!(process.state, ProcessState::New | ProcessState::Running | ProcessState::Stopping);
            widgets::pill(ui, tone, &text, busy);
            let mut detail = format!("PID {}", process.pid);
            if console.can_send() {
                detail.push_str(&format!(" · RCON 127.0.0.1:{}", process.rcon_port));
            } else if process.rcon_port <= 0 {
                detail.push_str(&format!(" · {}", l.tr("ConsoleRconDisabled")));
            }
            Some((detail, None))
        }
        None => {
            widgets::pill(ui, Tone::Neutral, l.tr("ConsoleNoLocalServer"), false);
            console.offline_log.as_ref().map(|path| (l.tr("ConsoleOfflineLog").to_string(), Some(path)))
        }
    };
    if let Some((text, path)) = detail {
        let label = ui.label(RichText::new(text).font(theme::regular(12.5)).color(p.text_muted));
        if let Some(path) = path {
            label.on_hover_text(path.display().to_string());
        }
    }
}

/// Clear and auto scroll of a log tab (right to left).
fn log_controls(ui: &mut Ui, s: &mut AppState, instance: usize) {
    let p = Palette::current(ui.ctx());
    let l = s.lang;
    let Some(console) = s.console.console_mut(instance) else { return };
    let Tab::Log(tab) = console.tab else { return };
    if icon_button(ui, icon::ERASER, l.tr("Clear")).clicked() {
        console.log_mut(tab).clear();
    }
    ui.label(RichText::new(l.tr("AutoScroll")).font(theme::regular(12.5)).color(p.text_muted));
    if widgets::toggle(ui, &mut console.autoscroll).changed() && console.autoscroll {
        console.jump = true;
    }
}

/// The console is in its own window: a large button docks it (`MixedConsolePopedOutView`).
fn docked_placeholder(ui: &mut Ui, s: &mut AppState, instance: usize) {
    let p = Palette::current(ui.ctx());
    let l = s.lang;
    let height = fill_height(ui, s.page_bottom - PANEL_BOTTOM, 0.0);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    let hovered = response.hovered();
    let painter = ui.painter();
    painter.rect(
        rect,
        CornerRadius::same(14),
        if hovered { p.raised } else { p.surface },
        Stroke::new(1.0, if hovered { p.border_strong } else { p.border }),
        egui::StrokeKind::Inside,
    );
    let center = rect.center();
    let glyph_color = if hovered { p.accent } else { p.text_muted };
    painter.text(
        center - vec2(0.0, 34.0),
        Align2::CENTER_CENTER,
        icon::ARROWS_IN_SIMPLE,
        FontId::proportional(60.0),
        glyph_color,
    );
    painter.text(center + vec2(0.0, 26.0), Align2::CENTER_CENTER, l.tr("Dock"), theme::bold(25.0), p.text);
    painter.text(
        center + vec2(0.0, 56.0),
        Align2::CENTER_CENTER,
        l.t("Diese Konsole ist in einem eigenen Fenster.", "This console is in its own window."),
        theme::regular(13.0),
        p.text_muted,
    );
    if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        super::dock(s, instance);
    }
}

/// From here down to `end` (where the panel ends in the window), less `reserve`; at least `MIN_LOG_HEIGHT`. Measured
/// to the bottom of the clip area, the console grew by every step the page was scrolled and the page scrolled on
/// without end; `end` moves with the page.
fn fill_height(ui: &Ui, end: f32, reserve: f32) -> f32 {
    (end - ui.cursor().top() - reserve).max(MIN_LOG_HEIGHT)
}

/// Tabs, the row of the tab (filters, players, INI file), the log or the editor, the send box, down to `end`.
fn body(ui: &mut Ui, s: &mut AppState, instance: usize, end: f32) {
    let Some(tab) = s.console.console(instance).map(|c| c.tab) else { return };
    tabs(ui, s, instance, tab);
    ui.add_space(14.0);
    match tab {
        Tab::Log(LogTab::Console) => {
            sources(ui, s, instance);
            ui.add_space(8.0);
        }
        Tab::Log(LogTab::Players) => {
            players(ui, s, instance);
            ui.add_space(8.0);
        }
        Tab::Ini(file) => {
            ini_header(ui, s, instance, file);
            ui.add_space(8.0);
        }
        Tab::Log(_) => {}
    }
    // What follows the log (the gap and the send box) as tall as it was in the last frame, so that the panel fits the
    // window exactly and the page has nothing to scroll.
    let tail_id = egui::Id::unique(("console-tail", instance));
    let tail = ui.data(|d| d.get_temp::<f32>(tail_id)).unwrap_or(SEND_BOX_HEIGHT);
    let height = fill_height(ui, end, tail);
    match tab {
        Tab::Log(log) => log_view(ui, s, instance, log, height),
        Tab::Ini(file) => ini_editor(ui, s, instance, file, height),
    }
    let log_bottom = ui.min_rect().bottom();
    ui.add_space(10.0);
    send_box(ui, s, instance);
    let measured = ui.min_rect().bottom() - log_bottom;
    ui.data_mut(|d| d.insert_temp(tail_id, measured));
}

/// The tabs (they wrap in a narrow window); an INI tab with unsaved changes has a dot.
fn tabs(ui: &mut Ui, s: &mut AppState, instance: usize, current: Tab) {
    let p = Palette::current(ui.ctx());
    let l = s.lang;
    let mut chosen = None;
    if let Some(console) = s.console.console(instance) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for tab in Tab::all() {
                let (glyph, label, tip) = match tab {
                    Tab::Log(log) => {
                        let (name, tip) = log.texts(l);
                        (log.icon(), name.to_string(), tip)
                    }
                    Tab::Ini(file) => {
                        let dirty = if console.ini[file.index()].is_dirty() { " •" } else { "" };
                        (icon::NOTE_PENCIL, format!("{}{dirty}", file.file_name()), l.tr("ConsoleIniTabTip"))
                    }
                };
                if tab_button(ui, glyph, &label, tab == current).on_hover_text(tip).clicked() {
                    chosen = Some(tab);
                }
            }
        });
    }
    let y = ui.cursor().top();
    ui.painter().line_segment(
        [egui::pos2(ui.max_rect().left(), y), egui::pos2(ui.max_rect().right(), y)],
        Stroke::new(1.0, p.border),
    );
    if let Some(tab) = chosen {
        super::select_tab(s, instance, tab);
    }
}

/// The source filters of the Console tab (`ConsoleLogFilterViewModel`), saved per instance. RCon answers and sent
/// commands are always shown, as in the original.
fn sources(ui: &mut Ui, s: &mut AppState, instance: usize) {
    let p = Palette::current(ui.ctx());
    let l = s.lang;
    ui.horizontal(|ui| {
        widgets::caps(ui, l.t("Quellen", "Sources"));
        filter_chip(ui, "RCon", p.info, true, false).on_hover_text(l.t(
            "RCon-Antworten und gesendete Befehle stehen immer in der Konsole.",
            "RCon answers and sent commands are always in the console.",
        ));
        for (source, name, color) in [
            (ConsoleLogSource::ServerLog, l.tr("ServerLogs"), p.text_muted),
            (ConsoleLogSource::Trebuchet, l.tr("TrebuchetLogs"), p.accent),
        ] {
            let on = s.store.ui.instance_filter(instance, source);
            if filter_chip(ui, name, color, on, true).clicked() {
                s.store.ui.set_instance_filter(instance, source, !on);
                s.store.changed(File::Ui);
            }
        }
    });
}

/// The connected players above the Players tab (`OnlinePlayers`).
fn players(ui: &mut Ui, s: &AppState, instance: usize) {
    let p = Palette::current(ui.ctx());
    let l = s.lang;
    let Some(console) = s.console.console(instance) else { return };
    let online = console.players.online_label();
    Frame::new()
        .fill(p.well)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(l.tr("ConsolePlayersOnline")).font(theme::semibold(13.0)).color(p.text));
                let text = if online.is_empty() { "–".to_string() } else { online };
                ui.label(RichText::new(text).font(theme::regular(13.0)).color(p.text_muted));
            });
        });
}

/// Path, state and hint of an INI tab, Reload and Save.
fn ini_header(ui: &mut Ui, s: &mut AppState, instance: usize, file: IniFile) {
    let p = Palette::current(ui.ctx());
    let l = s.lang;
    let Some(console) = s.console.console(instance) else { return };
    let tab = &console.ini[file.index()];
    let (path, status, dirty) =
        (tab.path.as_ref().map(|x| x.display().to_string()).unwrap_or_default(), tab.status.clone(), tab.is_dirty());
    let mut action = None;
    ui.horizontal(|ui| {
        let width = (ui.available_width() - 250.0).max(200.0);
        ui.vertical(|ui| {
            ui.set_max_width(width);
            ui.spacing_mut().item_spacing.y = 3.0;
            if !path.is_empty() {
                ui.add(egui::Label::new(RichText::new(path).font(FontId::monospace(11.5)).color(p.text_muted)));
            }
            if !status.is_empty() {
                ui.label(RichText::new(status).font(theme::regular(12.5)).color(p.text));
            }
            ui.label(
                RichText::new(l.tr("ConsoleIniManagedHint")).font(theme::regular(12.0)).italics().color(p.text_muted),
            );
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let save = button_enabled(ui, Kind::Primary, Some(icon::FLOPPY_DISK), l.tr("Save"), dirty)
                .on_hover_text(format!("{}+S", l.t("Strg", "Ctrl")));
            if save.clicked() {
                action = Some(true);
            }
            if widgets::button(ui, Kind::Secondary, Some(icon::ARROWS_CLOCKWISE), l.tr("ConsoleIniReload")).clicked() {
                action = Some(false);
            }
        });
    });
    if dirty && ui.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::S))) {
        action = Some(true);
    }
    if let Some(save) = action {
        super::ini_action(s, instance, file, save);
    }
}

/// The log of a tab, newest at the bottom. Only the visible lines are laid out.
fn log_view(ui: &mut Ui, s: &mut AppState, instance: usize, tab: LogTab, height: f32) {
    let p = Palette::current(ui.ctx());
    let l = s.lang;
    let server_log = s.store.ui.instance_filter(instance, ConsoleLogSource::ServerLog);
    let trebuchet = s.store.ui.instance_filter(instance, ConsoleLogSource::Trebuchet);
    let Some(console) = s.console.console_mut(instance) else { return };
    let generation = console.log(tab).generation();
    let jump = console.autoscroll && (console.jump || console.seen[tab.index()] != generation);
    console.jump = false;
    console.seen[tab.index()] = generation;
    let buffer = console.log_mut(tab);
    let frame = Frame::new()
        .fill(p.console_bg)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(16, 14));
    // The frame is `height` tall with its margins and its border.
    let inner = (height - frame.total_margin().sum().y).max(60.0);
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.set_height(inner);
        ScrollArea::vertical()
            .id_salt(("console-log", instance, tab))
            .auto_shrink([false, false])
            .max_height(inner)
            .show_viewport(ui, |ui, viewport| {
                let filter = if tab == LogTab::Console { (server_log, trebuchet) } else { (true, true) };
                let empty = l.t("Noch keine Zeilen.", "No lines yet.");
                log_lines(ui, buffer, filter, viewport, p, jump, empty);
            });
    });
}

/// Rows a line takes at `columns` characters per row (an estimate until it was laid out: words wrap whole).
fn estimate_rows(line: &LogLine, columns: usize) -> usize {
    let prefix = line.time.chars().count() + line.category.chars().count().max(CATEGORY_WIDTH) + 3;
    line.text
        .split('\n')
        .enumerate()
        .map(|(i, part)| {
            let length = part.chars().count() + if i == 0 { prefix } else { 0 };
            length.div_ceil(columns).max(1)
        })
        .sum()
}

fn log_lines(
    ui: &mut Ui,
    buffer: &mut LogBuffer,
    filter: (bool, bool),
    viewport: Rect,
    p: &Palette,
    jump: bool,
    empty: &str,
) {
    ui.spacing_mut().item_spacing.y = 0.0;
    let width = ui.available_width();
    let font = FontId::monospace(LOG_FONT_SIZE);
    let (row, glyph) = ui.fonts_mut(|f| (f.row_height(&font), f.glyph_width(&font, '0')));
    let columns = ((width / glyph.max(1.0)).floor() as usize).max(1);
    buffer.layout(width, filter, |line| estimate_rows(line, columns) as f32 * row + LINE_GAP);
    if buffer.visible_line(0).is_none() {
        ui.label(RichText::new(empty).font(font).color(p.text_muted));
        return;
    }
    // Lines above the visible part.
    let (mut next, top) = buffer.first_at(viewport.min.y);
    ui.add_space(top);
    // The visible lines, laid out (selectable together).
    let mut bottom = top;
    while bottom < viewport.max.y {
        let Some(line) = buffer.visible_line(next) else { break };
        let galley = ui.fonts_mut(|f| f.layout_job(line_job(line, p, width)));
        let height = galley.size().y + LINE_GAP;
        buffer.measure(next, height);
        ui.add(egui::Label::new(galley).selectable(true));
        ui.add_space(LINE_GAP);
        bottom += height;
        next += 1;
    }
    // Lines below it.
    ui.add_space((buffer.total_height() - bottom).max(0.0));
    if jump {
        ui.scroll_to_cursor(Some(Align::BOTTOM));
    }
}

/// Colours of the category column and of the text.
fn line_colors(style: LineStyle, p: &Palette) -> (Color32, Color32) {
    match style {
        LineStyle::Error => (p.danger, p.danger),
        LineStyle::Warning => (p.warning, p.warning),
        LineStyle::Chat => (p.purple, p.text),
        LineStyle::Rcon | LineStyle::Input => (p.info, p.info),
        LineStyle::Trebuchet => (p.accent, p.text),
        LineStyle::Normal => (p.text_muted, p.text),
    }
}

/// A log line: time, category column, text; long lines wrap inside the console.
fn line_job(line: &LogLine, p: &Palette, width: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = width;
    let font = FontId::monospace(LOG_FONT_SIZE);
    let format = |color: Color32| TextFormat { font_id: font.clone(), color, ..Default::default() };
    let (category, text) = line_colors(line.style, p);
    job.append(&line.time, 0.0, format(p.text_muted));
    job.append(&format!("{:<width$}", line.category, width = CATEGORY_WIDTH), 14.0, format(category));
    job.append(&line.text, 10.0, format(text));
    job
}

/// The INI text in colours (`IniHighlighting.xshd`).
fn ini_job(text: &str, p: &Palette) -> LayoutJob {
    let mut job = LayoutJob::default();
    let font = FontId::monospace(LOG_FONT_SIZE);
    for (range, style) in highlight(text) {
        let color = match style {
            IniStyle::Section => p.info,
            IniStyle::Key => p.warning,
            IniStyle::Comment => p.success,
            IniStyle::Text => p.text,
        };
        job.append(&text[range], 0.0, TextFormat { font_id: font.clone(), color, ..Default::default() });
    }
    job
}

/// The editor of an INI tab: line numbers, no wrapping, highlighted.
fn ini_editor(ui: &mut Ui, s: &mut AppState, instance: usize, file: IniFile, height: f32) {
    let p = Palette::current(ui.ctx());
    let Some(console) = s.console.console_mut(instance) else { return };
    let tab = &mut console.ini[file.index()];
    let font = FontId::monospace(LOG_FONT_SIZE);
    let frame = Frame::new()
        .fill(p.console_bg)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(12, 12));
    let inner = (height - frame.total_margin().sum().y).max(60.0);
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.set_height(inner);
        ScrollArea::both().id_salt(("console-ini", instance, file)).auto_shrink([false, false]).max_height(inner).show(
            ui,
            |ui| {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    let rows = tab.text.split('\n').count().max(1);
                    let digits = rows.to_string().len();
                    let numbers: Vec<String> = (1..=rows).map(|n| format!("{n:>digits$}")).collect();
                    ui.label(RichText::new(numbers.join("\n")).font(font.clone()).color(p.text_faint));
                    let mut layouter = |ui: &Ui, text: &dyn egui::TextBuffer, _wrap: f32| {
                        ui.fonts_mut(|f| f.layout_job(ini_job(text.as_str(), p)))
                    };
                    ui.add(
                        egui::TextEdit::multiline(&mut tab.text)
                            .id_salt(("console-ini-text", instance, file))
                            .code_editor()
                            .font(font.clone())
                            .frame(Frame::NONE)
                            .margin(Margin::ZERO)
                            .desired_rows(rows)
                            .desired_width(f32::INFINITY)
                            .lock_focus(true)
                            .layouter(&mut layouter),
                    );
                });
            },
        );
    });
}

/// The send box (`BottomToolbar`): method, text with history, Send.
fn send_box(ui: &mut Ui, s: &mut AppState, instance: usize) {
    let p = Palette::current(ui.ctx());
    let l = s.lang;
    let history = &s.store.ui.console_history;
    let Some(console) = s.console.consoles.get_mut(instance) else { return };
    let can_send = console.can_send();
    let mut send = false;
    Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let methods =
                    [("", l.tr("ConsoleMethodCommand")), ("", "broadcast"), ("", "server (Pippi)"), ("", "totpop")];
                ui.add_enabled_ui(can_send, |ui| {
                    segmented(ui, ("console-method", instance), &methods, &mut console.method)
                        .on_hover_text(l.tr("ConsoleMethodTip"));
                });
                let id = egui::Id::unique(("console-command", instance));
                // Up and Down browse the history while the box has the focus.
                let mut browsed = false;
                if ui.memory(|m| m.has_focus(id)) {
                    for (key, direction) in [(Key::ArrowUp, -1), (Key::ArrowDown, 1)] {
                        if ui.input_mut(|i| i.consume_key(Modifiers::NONE, key)) {
                            console.browse_history(history, direction);
                            browsed = true;
                        }
                    }
                }
                let width = (ui.available_width() - 110.0).max(120.0);
                let response = ui.add_enabled(
                    can_send,
                    egui::TextEdit::singleline(&mut console.command)
                        .id(id)
                        .hint_text(l.tr("ConsoleCommandPlaceholder"))
                        .char_limit(COMMAND_LIMIT)
                        .desired_width(width)
                        .margin(Margin::symmetric(10, 8)),
                );
                if browsed && let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id) {
                    let end = CCursor::new(console.command.chars().count());
                    state.cursor.set_char_range(Some(CCursorRange::one(end)));
                    state.store(ui.ctx(), id);
                }
                if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    send = true;
                    response.request_focus();
                }
                let ready = can_send && !console.command.is_empty();
                if button_enabled(ui, Kind::Primary, Some(icon::PAPER_PLANE_RIGHT), l.t("Senden", "Send"), ready)
                    .clicked()
                {
                    send = true;
                }
            });
        });
    if send && can_send {
        super::send(s, instance);
    }
}

/// A tab of the tab bar: label with icon, accent bar under the open one.
fn tab_button(ui: &mut Ui, glyph: &str, label: &str, active: bool) -> egui::Response {
    let p = Palette::current(ui.ctx());
    let text = format!("{glyph}  {label}");
    let font = if active { theme::semibold(13.0) } else { theme::regular(13.0) };
    let galley = ui.painter().layout_no_wrap(text, font, Color32::PLACEHOLDER);
    let (rect, response) = ui.allocate_exact_size(galley.size() + vec2(20.0, 18.0), Sense::click());
    let color = if active || response.hovered() { p.text } else { p.text_muted };
    if response.hovered() && !active {
        ui.painter().rect_filled(rect.shrink2(vec2(0.0, 3.0)), CornerRadius::same(8), p.raised);
    }
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, color);
    if active {
        let bar = Rect::from_min_max(
            egui::pos2(rect.left() + 8.0, rect.bottom() - 2.5),
            egui::pos2(rect.right() - 8.0, rect.bottom()),
        );
        ui.painter().rect_filled(bar, CornerRadius::same(2), p.accent);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A source filter: a chip with a dot in the colour of the source, filled while the source is shown.
fn filter_chip(ui: &mut Ui, label: &str, color: Color32, on: bool, clickable: bool) -> egui::Response {
    let p = Palette::current(ui.ctx());
    let galley = ui.painter().layout_no_wrap(label.to_owned(), theme::semibold(12.0), Color32::PLACEHOLDER);
    let sense = if clickable { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(galley.size() + vec2(34.0, 10.0), sense);
    let (fill, stroke, fg) = if on {
        (p.soft(color), Stroke::new(1.0, tint(color, 0.45)), p.text)
    } else {
        (Color32::TRANSPARENT, Stroke::new(1.0, p.border), p.text_faint)
    };
    ui.painter().rect(rect, CornerRadius::same(13), fill, stroke, egui::StrokeKind::Inside);
    ui.painter().circle_filled(
        egui::pos2(rect.left() + 13.0, rect.center().y),
        3.5,
        if on { color } else { p.text_faint },
    );
    ui.painter().galley(egui::pos2(rect.left() + 23.0, rect.center().y - galley.size().y / 2.0), galley, fg);
    if clickable { response.on_hover_cursor(egui::CursorIcon::PointingHand) } else { response }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panels::console::buffer::LineSource;

    fn line(category: &str, text: &str) -> LogLine {
        LogLine {
            time: "14:02:11".into(),
            source: LineSource::Server,
            style: LineStyle::Normal,
            category: category.into(),
            text: text.into(),
        }
    }

    #[test]
    fn rows_are_estimated_from_the_monospace_columns() {
        // 8 + 15 + 3 = 26 characters before the text.
        assert_eq!(estimate_rows(&line("LogNet", "x"), 80), 1);
        assert_eq!(estimate_rows(&line("LogNet", &"x".repeat(60)), 80), 2);
        assert_eq!(estimate_rows(&line("LogNet", "a\nb\n"), 80), 3);
        assert_eq!(estimate_rows(&line("LogNet", ""), 1), 26);
    }

    #[test]
    fn ini_text_keeps_every_byte() {
        let p = &Palette::SCHATTEN;
        let text = "[URL]\r\nPort=7777\n; c\n";
        let job = ini_job(text, p);
        assert_eq!(job.text, text);
        assert_eq!(job.sections.len(), 4);
        let shown = line_job(&line("LogNet", "Join"), p, 400.0);
        assert_eq!(shown.text, "14:02:11LogNet         Join");
        assert_eq!(line_colors(LineStyle::Chat, p), (p.purple, p.text));
    }
}
