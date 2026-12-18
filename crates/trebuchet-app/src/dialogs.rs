//! Modal dialogs: port of `DialogueBox` and the dialogues of `Trebuchet/ViewModels/InnerContainer`.
//!
//! As in the original (`await DialogueBox.OpenAsync(dialogue)`), a flow asks and waits for the answer:
//! `dialogs.confirm(title, text).await`. Any task can ask; the window shows one dialog at a time, the oldest first,
//! and answers it through a oneshot channel. `Dialogs` is cheap to clone and `Send`.

// Every dialogue of the original is here; the panels start using the rest as they are connected (phase 5).

use crate::i18n::Lang;
use crate::theme::{self, Palette, tint};
use crate::widgets::{self, Kind};
use egui::{Align, CornerRadius, Frame, Key, Layout, Margin, RichText, Sense, Stroke, Ui, vec2};
use egui_phosphor::regular as icon;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::oneshot;

/// Checks an input and says what is wrong with it (`ValidatedInputDialogue`).
pub type Validator = Box<dyn Fn(&str) -> Result<(), String> + Send>;

/// What the stop, restart and pause dialogues offer (`ServerActionDelayDialogue`).
#[derive(Debug, Clone)]
pub struct DelayRequest {
    pub title: String,
    pub text: String,
    pub presets_minutes: Vec<u32>,
    /// Label of the "now" choice; `None` leaves it out.
    pub now_label: Option<String>,
    pub confirm_label: String,
    pub custom_minutes: u32,
}

impl DelayRequest {
    /// Longest delay that can be typed in (`ServerActionDelayDialogue.MaximumMinutes`).
    pub const MAXIMUM_MINUTES: u32 = 1440;

    /// Stop a server: now, 1, 5, 10, 15, 30, 60 minutes or another time.
    pub fn stop(lang: Lang, instance: usize) -> Self {
        Self {
            title: lang.tr("ServerStopDelayTitle").into(),
            text: lang.tf("ServerStopDelayText", &[&instance]),
            presets_minutes: vec![1, 5, 10, 15, 30, 60],
            now_label: Some(lang.tr("DelayNow").into()),
            confirm_label: lang.tr("DelayStart").into(),
            custom_minutes: 20,
        }
    }

    /// Restart a server: as stop, plus 2 hours.
    pub fn restart(lang: Lang, instance: usize) -> Self {
        Self {
            title: lang.tr("ServerRestartDelayTitle").into(),
            text: lang.tf("ServerRestartDelayText", &[&instance]),
            presets_minutes: vec![1, 5, 10, 15, 30, 60, 120],
            ..Self::stop(lang, instance)
        }
    }

    /// Pause the automatic restarts; while a countdown runs, "only cancel" is offered too.
    pub fn pause(lang: Lang, instance: usize, countdown_running: bool) -> Self {
        Self {
            title: lang.tr("PauseRestartsTitle").into(),
            text: lang.tf("PauseRestartsText", &[&instance]),
            presets_minutes: vec![30, 60, 120, 180, 240, 360],
            now_label: countdown_running.then(|| lang.tr("PauseNone").into()),
            confirm_label: lang.tr("PauseStart").into(),
            custom_minutes: 90,
        }
    }
}

/// `ServerActionDelayDialogue.FormatMinutes`: whole hours as hours.
pub fn format_minutes(lang: Lang, minutes: u32) -> String {
    if minutes >= 60 && minutes.is_multiple_of(60) {
        lang.tf("DelayHours", &[&(minutes / 60)])
    } else {
        lang.tf("DelayMinutes", &[&minutes])
    }
}

/// Progress of a long operation (`OnBoardingProgress`); the dialog closes when the handle is dropped.
pub struct ProgressHandle {
    state: Arc<Mutex<ProgressState>>,
    ctx: egui::Context,
}

#[derive(Default)]
struct ProgressState {
    done: f64,
    total: f64,
    detail: String,
    closed: bool,
}

impl ProgressHandle {
    /// `done` of `total`; a total of 0 shows an indeterminate bar.
    pub fn set(&self, done: f64, total: f64) {
        if let Ok(mut s) = self.state.lock() {
            s.done = done;
            s.total = total;
        }
        self.ctx.request_repaint();
    }

    pub fn detail(&self, text: impl Into<String>) {
        if let Ok(mut s) = self.state.lock() {
            s.detail = text.into();
        }
        self.ctx.request_repaint();
    }

    /// Sets the progress from 0 to 1, from any thread; it does not keep the dialog open.
    pub fn reporter(&self) -> impl Fn(f64) + Send + Sync + 'static {
        let (state, ctx) = (self.state.clone(), self.ctx.clone());
        move |value| {
            if let Ok(mut s) = state.lock() {
                s.done = value.clamp(0.0, 1.0);
                s.total = 1.0;
            }
            ctx.request_repaint();
        }
    }

    /// Closes the dialog (as dropping the handle does).
    pub fn close(self) {}
}

impl Drop for ProgressHandle {
    fn drop(&mut self) {
        if let Ok(mut s) = self.state.lock() {
            s.closed = true;
        }
        self.ctx.request_repaint();
    }
}

enum Body {
    Message {
        error: bool,
        reply: Option<oneshot::Sender<()>>,
    },
    Confirm {
        danger: bool,
        confirm: String,
        reply: Option<oneshot::Sender<bool>>,
    },
    Branch {
        choices: Vec<(String, String)>,
        reply: Option<oneshot::Sender<Option<usize>>>,
    },
    Input {
        value: String,
        placeholder: String,
        multiline: bool,
        validate: Validator,
        error: Option<String>,
        reply: Option<oneshot::Sender<Option<String>>>,
    },
    Number {
        value: i64,
        min: i64,
        max: i64,
        reply: Option<oneshot::Sender<Option<i64>>>,
    },
    List {
        items: Vec<String>,
        selected: usize,
        reply: Option<oneshot::Sender<Option<usize>>>,
    },
    Directory {
        value: String,
        validate: Validator,
        error: Option<String>,
        reply: Option<oneshot::Sender<Option<PathBuf>>>,
    },
    Delay {
        request: DelayRequest,
        custom: u32,
        reply: Option<oneshot::Sender<Option<Duration>>>,
    },
    Language {
        selected: Lang,
        reply: Option<oneshot::Sender<Option<Lang>>>,
    },
    Update {
        notes: String,
        reply: Option<oneshot::Sender<bool>>,
    },
    Progress {
        state: Arc<Mutex<ProgressState>>,
        cancel: Option<tokio_util::sync::CancellationToken>,
    },
}

struct Pending {
    title: String,
    text: String,
    body: Body,
}

/// The dialogs of the window.
#[derive(Clone)]
pub struct Dialogs {
    queue: Arc<Mutex<VecDeque<Pending>>>,
    ctx: egui::Context,
}

impl Dialogs {
    pub fn new(ctx: egui::Context) -> Self {
        Self { queue: Arc::default(), ctx }
    }

    /// Whether a dialog is open (`DialogueBox.Active`).
    pub fn active(&self) -> bool {
        self.queue.lock().map(|q| !q.is_empty()).unwrap_or(false)
    }

    fn push(&self, title: impl Into<String>, text: impl Into<String>, body: Body) {
        if let Ok(mut q) = self.queue.lock() {
            q.push_back(Pending { title: title.into(), text: text.into(), body });
        }
        self.ctx.request_repaint();
    }

    /// A message with an OK button (`OnBoardingMessage`).
    pub async fn message(&self, title: impl Into<String>, text: impl Into<String>) {
        let (tx, rx) = oneshot::channel();
        self.push(title, text, Body::Message { error: false, reply: Some(tx) });
        let _ = rx.await;
    }

    /// An error (`OnBoardingError`).
    pub async fn error(&self, title: impl Into<String>, text: impl Into<String>) {
        let (tx, rx) = oneshot::channel();
        self.push(title, text, Body::Message { error: true, reply: Some(tx) });
        let _ = rx.await;
    }

    /// Yes or no (`OnBoardingConfirmation`).
    pub async fn confirm(&self, title: impl Into<String>, text: impl Into<String>, confirm: impl Into<String>) -> bool {
        self.confirm_with(title, text, confirm, false).await
    }

    /// Yes or no for something that cannot be undone: the confirm button is red.
    pub async fn confirm_danger(
        &self,
        title: impl Into<String>,
        text: impl Into<String>,
        confirm: impl Into<String>,
    ) -> bool {
        self.confirm_with(title, text, confirm, true).await
    }

    async fn confirm_with(
        &self,
        title: impl Into<String>,
        text: impl Into<String>,
        confirm: impl Into<String>,
        danger: bool,
    ) -> bool {
        let (tx, rx) = oneshot::channel();
        self.push(title, text, Body::Confirm { danger, confirm: confirm.into(), reply: Some(tx) });
        rx.await.unwrap_or(false)
    }

    /// One of several choices with a line each (`OnBoardingBranch`); `None` when cancelled.
    pub async fn branch(
        &self,
        title: impl Into<String>,
        text: impl Into<String>,
        choices: Vec<(String, String)>,
    ) -> Option<usize> {
        let (tx, rx) = oneshot::channel();
        self.push(title, text, Body::Branch { choices, reply: Some(tx) });
        rx.await.ok().flatten()
    }

    /// A checked line of text, e.g. a profile name (`OnBoardingNameSelection`, `ValidatedInputDialogue`).
    pub async fn input(
        &self,
        title: impl Into<String>,
        text: impl Into<String>,
        initial: impl Into<String>,
        placeholder: impl Into<String>,
        validate: Validator,
    ) -> Option<String> {
        let (tx, rx) = oneshot::channel();
        let body = Body::Input {
            value: initial.into(),
            placeholder: placeholder.into(),
            multiline: false,
            validate,
            error: None,
            reply: Some(tx),
        };
        self.push(title, text, body);
        rx.await.ok().flatten()
    }

    /// A checked block of text, e.g. a mod list to edit (`OnBoardingModlistImport`).
    pub async fn text(
        &self,
        title: impl Into<String>,
        text: impl Into<String>,
        content: impl Into<String>,
        validate: Validator,
    ) -> Option<String> {
        let (tx, rx) = oneshot::channel();
        let body = Body::Input {
            value: content.into(),
            placeholder: String::new(),
            multiline: true,
            validate,
            error: None,
            reply: Some(tx),
        };
        self.push(title, text, body);
        rx.await.ok().flatten()
    }

    /// A number in a range (`OnBoardingIntSlider`).
    pub async fn number(
        &self,
        title: impl Into<String>,
        text: impl Into<String>,
        min: i64,
        max: i64,
        value: i64,
    ) -> Option<i64> {
        let (tx, rx) = oneshot::channel();
        self.push(title, text, Body::Number { value: value.clamp(min, max), min, max, reply: Some(tx) });
        rx.await.ok().flatten()
    }

    /// One entry of a list (`OnBoardingListSelection`).
    pub async fn list(&self, title: impl Into<String>, text: impl Into<String>, items: Vec<String>) -> Option<usize> {
        let (tx, rx) = oneshot::channel();
        self.push(title, text, Body::List { items, selected: 0, reply: Some(tx) });
        rx.await.ok().flatten()
    }

    /// A folder, typed or picked (`OnBoardingDirectory`).
    pub async fn directory(
        &self,
        title: impl Into<String>,
        text: impl Into<String>,
        initial: impl Into<String>,
        validate: Validator,
    ) -> Option<PathBuf> {
        let (tx, rx) = oneshot::channel();
        self.push(title, text, Body::Directory { value: initial.into(), validate, error: None, reply: Some(tx) });
        rx.await.ok().flatten()
    }

    /// When to stop or restart, or how long to pause (`ServerActionDelayDialogue`); `None` when cancelled.
    pub async fn delay(&self, request: DelayRequest) -> Option<Duration> {
        let (tx, rx) = oneshot::channel();
        let (title, text, custom) = (request.title.clone(), request.text.clone(), request.custom_minutes);
        self.push(title, text, Body::Delay { request, custom, reply: Some(tx) });
        rx.await.ok().flatten()
    }

    /// The language at the first start (`OnBoardingLanguage`).
    pub async fn language(&self, current: Lang) -> Option<Lang> {
        let (tx, rx) = oneshot::channel();
        self.push("Language · Sprache · Langue", "", Body::Language { selected: current, reply: Some(tx) });
        rx.await.ok().flatten()
    }

    /// A new version with its release notes (`OnBoardingUpdate`): `true` installs it.
    pub async fn update(&self, title: impl Into<String>, text: impl Into<String>, notes: impl Into<String>) -> bool {
        let (tx, rx) = oneshot::channel();
        self.push(title, text, Body::Update { notes: notes.into(), reply: Some(tx) });
        rx.await.unwrap_or(false)
    }

    /// Progress of a long operation (`OnBoardingProgress`); cancellable when a token is given.
    pub fn progress(
        &self,
        title: impl Into<String>,
        text: impl Into<String>,
        cancel: Option<tokio_util::sync::CancellationToken>,
    ) -> ProgressHandle {
        let state = Arc::new(Mutex::new(ProgressState::default()));
        self.push(title, text, Body::Progress { state: state.clone(), cancel });
        ProgressHandle { state, ctx: self.ctx.clone() }
    }

    /// Shows the oldest open dialog. Call once per frame, after the panels.
    pub fn show(&self, ui: &mut Ui, lang: Lang) {
        let Ok(mut queue) = self.queue.lock() else { return };
        // Drop dialogs nobody waits for any more, and closed progress dialogs.
        queue.retain(|d| match &d.body {
            Body::Progress { state, .. } => !state.lock().map(|s| s.closed).unwrap_or(true),
            // An update question whose asker gave up waiting (no answer in time).
            Body::Update { reply: Some(reply), .. } => !reply.is_closed(),
            _ => true,
        });
        let Some(dialog) = queue.front_mut() else { return };
        let p = Palette::current(ui.ctx());
        let done = egui::Modal::new(egui::Id::unique("trebuchet-dialog"))
            .backdrop_color(egui::Color32::from_black_alpha(if p.dark { 150 } else { 110 }))
            .frame(
                Frame::new()
                    .fill(p.raised)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(CornerRadius::same(16))
                    .inner_margin(Margin::same(24))
                    .shadow(ui.visuals().window_shadow),
            )
            .show(ui.ctx(), |ui| {
                // Never taller than the window: what does not fit scrolls (else the top and bottom are cut off).
                // The area offers only the size of its last frame (the first: egui's default area size, 400 high), so
                // the room is set here, else a dialog could never grow past that and its buttons stayed scrolled away.
                let max_height = dialog_max_height(ui.ctx());
                ui.set_max_height(max_height);
                let width = dialog_width(ui.ctx(), matches!(dialog.body, Body::Input { multiline: true, .. }));
                egui::ScrollArea::vertical().max_height(max_height).show(ui, |ui| {
                    ui.set_width(width);
                    body(ui, dialog, lang)
                })
            })
            .inner
            .inner;
        if done {
            queue.pop_front();
            ui.ctx().request_repaint();
        }
    }
}

/// Height of the content of a dialog: the window less the margins of the frame and around it, at least 160.
fn dialog_max_height(ctx: &egui::Context) -> f32 {
    (ctx.content_rect().height() - 2.0 * (24.0 + 16.0)).max(160.0)
}

/// Width of the content of a dialog: 640, a block of text to edit (a mod list of long paths) 960; never wider than
/// the window less the margins of the frame and around it, at least 280.
fn dialog_width(ctx: &egui::Context, text_block: bool) -> f32 {
    let wanted: f32 = if text_block { 960.0 } else { 640.0 };
    wanted.min(ctx.content_rect().width() - 2.0 * (24.0 + 16.0)).max(280.0)
}

/// What [`footer`] takes below the notes of the update dialog: the spacing, its gap and the 34 px buttons.
const UPDATE_FOOTER_HEIGHT: f32 = 10.0 + 6.0 + 10.0 + 34.0 + 4.0;

/// Renders one dialog; `true` when it is answered.
fn body(ui: &mut Ui, d: &mut Pending, lang: Lang) -> bool {
    let p = Palette::current(ui.ctx());
    ui.spacing_mut().item_spacing.y = 10.0;
    let (glyph, color) = match &d.body {
        Body::Message { error: true, .. } => (icon::WARNING_CIRCLE, p.danger),
        Body::Confirm { danger: true, .. } => (icon::WARNING, p.danger),
        Body::Progress { .. } => (icon::HOURGLASS, p.info),
        Body::Delay { .. } => (icon::TIMER, p.warning),
        Body::Update { .. } => (icon::ARROW_LINE_DOWN, p.success),
        _ => (icon::INFO, p.accent),
    };
    ui.horizontal(|ui| {
        widgets::icon_tile(ui, glyph, color, 40.0);
        ui.add_space(4.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.label(RichText::new(&d.title).font(theme::bold(19.0)).color(p.text));
            if !d.text.is_empty() {
                ui.label(RichText::new(&d.text).font(theme::regular(13.5)).color(p.text_muted));
            }
        });
    });
    ui.add_space(4.0);
    let escape = ui.input(|i| i.key_pressed(Key::Escape));
    let enter = ui.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.shift);
    let cancel_label = lang.tr("Cancel");

    match &mut d.body {
        Body::Message { reply, .. } => {
            let ok = footer(ui, None, Some(("OK", Kind::Primary)));
            if ok == Some(true) || enter || escape {
                send(reply, ());
                return true;
            }
        }
        Body::Confirm { danger, confirm, reply } => {
            let kind = if *danger { Kind::Danger } else { Kind::Primary };
            match footer(ui, Some(cancel_label), Some((confirm.as_str(), kind))) {
                Some(answer) => {
                    send(reply, answer);
                    return true;
                }
                None if escape => {
                    send(reply, false);
                    return true;
                }
                None if enter && !*danger => {
                    send(reply, true);
                    return true;
                }
                None => {}
            }
        }
        Body::Branch { choices, reply } => {
            let mut chosen = None;
            for (i, (title, sub)) in choices.iter().enumerate() {
                if choice_row(ui, title, sub).clicked() {
                    chosen = Some(i);
                }
            }
            if footer(ui, Some(cancel_label), None) == Some(false) || escape {
                send(reply, None);
                return true;
            }
            if chosen.is_some() {
                send(reply, chosen);
                return true;
            }
        }
        Body::Input { value, placeholder, multiline, validate, error, reply } => {
            let edit = if *multiline {
                egui::TextEdit::multiline(value).desired_rows(20).code_editor()
            } else {
                egui::TextEdit::singleline(value).hint_text(placeholder.as_str())
            };
            let response = ui.add(edit.desired_width(f32::INFINITY).margin(Margin::symmetric(10, 8)));
            if !*multiline && !response.has_focus() && error.is_none() && value.is_empty() {
                response.request_focus();
            }
            if response.changed() {
                *error = None;
            }
            if let Some(e) = error {
                ui.label(RichText::new(format!("{}  {e}", icon::WARNING)).font(theme::regular(12.5)).color(p.danger));
            }
            let mut answer = footer(ui, Some(cancel_label), Some((lang.tr("Validate"), Kind::Primary)));
            if escape {
                answer = Some(false);
            } else if enter && !*multiline {
                answer = Some(true);
            }
            match answer {
                Some(true) => {
                    let text = if *multiline { value.clone() } else { value.trim().to_owned() };
                    match validate(&text) {
                        Ok(()) => {
                            send(reply, Some(text));
                            return true;
                        }
                        Err(e) => *error = Some(e),
                    }
                }
                Some(false) => {
                    send(reply, None);
                    return true;
                }
                None => {}
            }
        }
        Body::Number { value, min, max, reply } => {
            ui.horizontal(|ui| {
                ui.spacing_mut().slider_width = 360.0;
                ui.add(egui::Slider::new(value, *min..=*max).show_value(false));
                widgets::chip(ui, widgets::Tone::Accent, &value.to_string());
            });
            match footer(ui, Some(cancel_label), Some((lang.tr("Validate"), Kind::Primary))) {
                Some(true) => {
                    send(reply, Some(*value));
                    return true;
                }
                Some(false) => {
                    send(reply, None);
                    return true;
                }
                None if escape => {
                    send(reply, None);
                    return true;
                }
                None => {}
            }
        }
        Body::List { items, selected, reply } => {
            egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                for (i, item) in items.iter().enumerate() {
                    let active = *selected == i;
                    let text =
                        RichText::new(item).font(if active { theme::semibold(13.5) } else { theme::regular(13.5) });
                    let r = ui.add_sized(
                        vec2(ui.available_width(), 32.0),
                        egui::Button::new(text).fill(if active { tint(p.accent, 0.14) } else { p.well }),
                    );
                    if r.clicked() {
                        *selected = i;
                    }
                    if r.double_clicked() {
                        *selected = i;
                    }
                }
            });
            match footer(ui, Some(cancel_label), Some((lang.tr("Validate"), Kind::Primary))) {
                Some(true) if !items.is_empty() => {
                    send(reply, Some(*selected));
                    return true;
                }
                Some(false) => {
                    send(reply, None);
                    return true;
                }
                _ if escape => {
                    send(reply, None);
                    return true;
                }
                _ => {}
            }
        }
        Body::Directory { value, validate, error, reply } => {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(value)
                        .desired_width(ui.available_width() - 130.0)
                        .margin(Margin::symmetric(10, 8))
                        .font(egui::FontId::monospace(12.5)),
                );
                if widgets::button(ui, Kind::Secondary, Some(icon::FOLDER_OPEN), lang.t_browse()).clicked() {
                    let mut dialog = rfd::FileDialog::new();
                    if !value.is_empty() {
                        dialog = dialog.set_directory(value.as_str());
                    }
                    if let Some(dir) = dialog.pick_folder() {
                        *value = dir.display().to_string();
                        *error = None;
                    }
                }
            });
            if let Some(e) = error {
                ui.label(RichText::new(format!("{}  {e}", icon::WARNING)).font(theme::regular(12.5)).color(p.danger));
            }
            match footer(ui, Some(cancel_label), Some((lang.tr("Validate"), Kind::Primary))) {
                Some(true) => match validate(value.trim()) {
                    Ok(()) => {
                        send(reply, Some(PathBuf::from(value.trim())));
                        return true;
                    }
                    Err(e) => *error = Some(e),
                },
                Some(false) => {
                    send(reply, None);
                    return true;
                }
                None if escape => {
                    send(reply, None);
                    return true;
                }
                None => {}
            }
        }
        Body::Delay { request, custom, reply } => {
            let mut chosen = None;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                if let Some(now) = &request.now_label
                    && widgets::button(ui, Kind::Secondary, Some(icon::LIGHTNING), now).clicked()
                {
                    chosen = Some(Duration::ZERO);
                }
                for &m in &request.presets_minutes {
                    if widgets::button(ui, Kind::Secondary, None, &format_minutes(lang, m)).clicked() {
                        chosen = Some(Duration::from_secs(u64::from(m) * 60));
                    }
                }
            });
            ui.add_space(2.0);
            Frame::new().fill(p.well).corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(10)).show(
                ui,
                |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(lang.tr("DelayCustom")).font(theme::semibold(13.0)).color(p.text));
                        ui.add(egui::DragValue::new(custom).range(1..=DelayRequest::MAXIMUM_MINUTES).speed(1.0));
                        ui.label(RichText::new(lang.tr("DelayMinutesUnit")).color(p.text_muted));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let valid = (1..=DelayRequest::MAXIMUM_MINUTES).contains(custom);
                            if widgets::button_enabled(
                                ui,
                                Kind::Primary,
                                Some(icon::TIMER),
                                &request.confirm_label,
                                valid,
                            )
                            .clicked()
                            {
                                chosen = Some(Duration::from_secs(u64::from(*custom) * 60));
                            }
                        });
                    });
                },
            );
            if chosen.is_some() {
                send(reply, chosen);
                return true;
            }
            if footer(ui, Some(cancel_label), None) == Some(false) || escape {
                send(reply, None);
                return true;
            }
        }
        Body::Language { selected, reply } => {
            for l in Lang::ALL {
                let sub = match l {
                    Lang::En => "Trebuchet in English",
                    Lang::De => "Trebuchet auf Deutsch",
                    Lang::Fr => "Trebuchet en français",
                };
                let r = choice_row(ui, l.native_name(), sub);
                if r.clicked() {
                    *selected = l;
                    send(reply, Some(l));
                    return true;
                }
            }
        }
        Body::Update { notes, reply } => {
            // The notes scroll in what the window leaves below the title, so the buttons always stay in view (a
            // small window would otherwise push them below the scrolling of the whole dialog).
            let room = dialog_max_height(ui.ctx()) - ui.min_rect().height() - UPDATE_FOOTER_HEIGHT;
            egui::ScrollArea::vertical().max_height(room.clamp(60.0, 320.0)).show(ui, |ui| {
                Frame::new().fill(p.well).corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(12)).show(
                    ui,
                    |ui| {
                        ui.set_width(ui.available_width());
                        markdown(ui, notes);
                    },
                );
            });
            match footer(ui, Some(lang.t_later()), Some((lang.t_install(), Kind::Primary))) {
                Some(answer) => {
                    send(reply, answer);
                    return true;
                }
                None if escape => {
                    send(reply, false);
                    return true;
                }
                None => {}
            }
        }
        Body::Progress { state, cancel } => {
            let (done, total, detail) = state.lock().map(|s| (s.done, s.total, s.detail.clone())).unwrap_or_default();
            let width = ui.available_width();
            if total > 0.0 {
                widgets::progress(ui, (done / total) as f32, p.accent, width);
                ui.label(
                    RichText::new(format!("{:.0} %", done / total * 100.0)).font(theme::semibold(12.5)).color(p.accent),
                );
            } else {
                // Indeterminate: a segment that runs along the track.
                let t = (ui.input(|i| i.time) * 0.6).fract() as f32;
                let (rect, _) = ui.allocate_exact_size(vec2(width, 6.0), Sense::hover());
                ui.painter().rect_filled(rect, CornerRadius::same(3), p.well);
                let seg =
                    egui::Rect::from_min_size(rect.min + vec2((width - width * 0.3) * t, 0.0), vec2(width * 0.3, 6.0));
                ui.painter().rect_filled(seg, CornerRadius::same(3), p.accent);
                widgets::animate(ui.ctx());
            }
            if !detail.is_empty() {
                ui.add(
                    egui::Label::new(RichText::new(detail).font(theme::regular(12.0)).color(p.text_muted)).truncate(),
                );
            }
            if let Some(token) = cancel {
                let can = !token.is_cancelled();
                right_row(ui, |ui| {
                    let label = if can { lang.tr("Cancel") } else { lang.tr("Cancelling") };
                    if widgets::button_enabled(ui, Kind::Ghost, Some(icon::X), label, can).clicked() {
                        token.cancel();
                    }
                });
            }
        }
    }
    false
}

/// Buttons aligned right in a row only as tall as they are. `with_layout(right_to_left(Align::Center))` would centre
/// them in all the height left: a dialog sizes itself to what it holds, so it kept the height of a taller dialog
/// before it (up to taller than the window).
fn right_row<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.with_layout(Layout::right_to_left(Align::Min), add).inner
}

/// Cancel (left of) confirm, aligned right. `Some(true)` confirm, `Some(false)` cancel.
fn footer(ui: &mut Ui, cancel: Option<&str>, confirm: Option<(&str, Kind)>) -> Option<bool> {
    let mut answer = None;
    ui.add_space(6.0);
    right_row(ui, |ui| {
        if let Some((label, kind)) = confirm
            && widgets::button(ui, kind, None, label).clicked()
        {
            answer = Some(true);
        }
        if let Some(label) = cancel
            && widgets::button(ui, Kind::Ghost, None, label).clicked()
        {
            answer = Some(false);
        }
    });
    answer
}

/// A large choice with a title and a line below (`OnBoardingChoice`).
fn choice_row(ui: &mut Ui, title: &str, sub: &str) -> egui::Response {
    let p = Palette::current(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 58.0), Sense::click());
    let hovered = response.hovered();
    ui.painter().rect(
        rect,
        CornerRadius::same(12),
        if hovered { tint(p.accent, if p.dark { 0.12 } else { 0.08 }) } else { p.well },
        Stroke::new(1.0, if hovered { tint(p.accent, 0.6) } else { p.border }),
        egui::StrokeKind::Inside,
    );
    ui.painter().text(
        egui::pos2(rect.left() + 16.0, rect.top() + 20.0),
        egui::Align2::LEFT_CENTER,
        title,
        theme::semibold(14.0),
        p.text,
    );
    ui.painter().text(
        egui::pos2(rect.left() + 16.0, rect.top() + 39.0),
        egui::Align2::LEFT_CENTER,
        sub,
        theme::regular(12.0),
        p.text_muted,
    );
    ui.painter().text(
        egui::pos2(rect.right() - 16.0, rect.center().y),
        egui::Align2::RIGHT_CENTER,
        icon::CARET_RIGHT,
        egui::FontId::proportional(16.0),
        if hovered { p.accent } else { p.text_faint },
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Release notes: headings, bullets and paragraphs (enough for GitHub release notes).
fn markdown(ui: &mut Ui, text: &str) {
    let p = Palette::current(ui.ctx());
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(h) = trimmed.strip_prefix("## ").or_else(|| trimmed.strip_prefix("# ")) {
            ui.add_space(4.0);
            ui.label(RichText::new(h).font(theme::semibold(15.0)).color(p.text));
        } else if let Some(item) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("•").color(p.accent));
                ui.label(RichText::new(item.replace("**", "")).font(theme::regular(13.0)).color(p.text));
            });
        } else if !trimmed.is_empty() {
            ui.label(RichText::new(trimmed.replace("**", "")).font(theme::regular(13.0)).color(p.text_muted));
        }
    }
}

fn send<T>(reply: &mut Option<oneshot::Sender<T>>, value: T) {
    if let Some(tx) = reply.take() {
        let _ = tx.send(value);
    }
}

/// Labels that the resources of the original do not have.
trait DialogTexts {
    fn t_browse(self) -> &'static str;
    fn t_later(self) -> &'static str;
    fn t_install(self) -> &'static str;
}

impl DialogTexts for Lang {
    fn t_browse(self) -> &'static str {
        match self {
            Lang::De => "Durchsuchen",
            Lang::Fr => "Parcourir",
            Lang::En => "Browse",
        }
    }

    fn t_later(self) -> &'static str {
        match self {
            Lang::De => "Später",
            Lang::Fr => "Plus tard",
            Lang::En => "Later",
        }
    }

    fn t_install(self) -> &'static str {
        match self {
            Lang::De => "Installieren",
            Lang::Fr => "Installer",
            Lang::En => "Install",
        }
    }
}

/// `--demo-dialog <kind>`: a sample of each dialog, for screenshots and trying the look.
pub fn demo(state: &crate::app::AppState, kind: &str) {
    if kind == "crash" {
        use trebuchet_launcher::game_crash::{CrashKind, GameCrash};
        let crash = GameCrash {
            reason: vec![
                "ObjectSerializationError: /Game/Characters/BaseBPCombat (0xCDEAB3F9043ED400) - BP_CollisionComponent_C \
                 /Game/Characters/BaseBPCombat.BaseBPCombat_C:BP_CollisionComponent_GEN_VARIABLE: Serial size \
                 mismatch: Expected read size 22, Actual read size 32"
                    .into(),
            ],
            kind: CrashKind::DataMismatch,
            log: PathBuf::from(r"D:\SteamLibrary\steamapps\common\Conan Exiles\ConanSandbox\Saved\Logs\ConanSandbox.log"),
        };
        crate::operations::show_game_crash(state, std::sync::Arc::new(crash));
        return;
    }
    let lang = state.lang;
    let kind = kind.to_owned();
    state.spawn(move |dialogs, _events| async move {
        match kind.as_str() {
            "delay" => {
                dialogs.delay(DelayRequest::restart(lang, 0)).await;
            }
            "pause" => {
                dialogs.delay(DelayRequest::pause(lang, 0, true)).await;
            }
            "confirm" => {
                dialogs
                    .confirm_danger(lang.tr("CancelCountdownTitle"), lang.tf("CancelCountdownText", &[&0]), lang.tr("Yes"))
                    .await;
            }
            "branch" => {
                let choices = vec![
                    (lang.tr("OnBoardingManageConanYes").to_owned(), lang.tr("OnBoardingManageConanYesSub").to_owned()),
                    (lang.tr("OnBoardingManageConanNo").to_owned(), lang.tr("OnBoardingManageConanNoSub").to_owned()),
                ];
                dialogs.branch(lang.tr("OnBoardingManageConan"), lang.tr("OnBoardingManageConanText"), choices).await;
            }
            "input" => {
                dialogs.input("Neue Mod-Liste", "Wie soll die Liste heißen?", "", "PvE-Hauptliste", Box::new(|v| {
                    if v.is_empty() { Err("Der Name darf nicht leer sein.".into()) } else { Ok(()) }
                }))
                .await;
            }
            "progress" => {
                let token = tokio_util::sync::CancellationToken::new();
                let progress = dialogs.progress("Saves kopieren", "Kopiere 2.418 Dateien nach D:\\Trebuchet", Some(token));
                progress.set(41.0, 100.0);
                progress.detail("ClientProfiles\\Hauptcharakter\\game.db");
                tokio::time::sleep(Duration::from_secs(3600)).await;
            }
            "language" => {
                dialogs.language(lang).await;
            }
            "update" => {
                // As long as real notes, so a small window shows whether the buttons stay in view.
                let notes = "## 0.10.1\n- Mods laden über steamroom schneller\n- **Neu:** Dashboard oben in der Navigation\n\
                    - Backups lassen sich mit Zstandard packen\n- Alle Abhängigkeiten auf dem neuesten Stand\n\
                    - Der Start eines Servers wird gemessen und erklärt\n- „Beenden“ schließt auch das Absturzfenster\n\
                    - Ein Absturz des Spiels wird mit dem Grund aus seinem Log angezeigt\n## 0.10.0\n- Erste Rust-Version";
                dialogs.update("Neue Version 0.10.1", "Trebuchet kann sich jetzt aktualisieren.", notes).await;
            }
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delay_presets_follow_the_original() {
        let stop = DelayRequest::stop(Lang::En, 0);
        assert_eq!(stop.presets_minutes, [1, 5, 10, 15, 30, 60]);
        assert!(stop.now_label.is_some());
        let restart = DelayRequest::restart(Lang::En, 0);
        assert_eq!(restart.presets_minutes.last(), Some(&120));
        let pause = DelayRequest::pause(Lang::De, 1, false);
        assert_eq!(pause.presets_minutes, [30, 60, 120, 180, 240, 360]);
        assert!(pause.now_label.is_none());
        assert_eq!(DelayRequest::pause(Lang::De, 1, true).now_label.as_deref(), Some("Nur abbrechen"));
    }

    /// Draws the open dialog `frames` times in a window of `size`; the height of the dialog after the last.
    fn dialog_height(ctx: &egui::Context, dialogs: &Dialogs, size: egui::Vec2, frames: usize) -> f32 {
        let mut height = 0.0;
        for _ in 0..frames {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| dialogs.show(ui, Lang::De));
            // Headless: no renderer takes the font textures.
            output.textures_delta.clear();
            height = ctx.memory(|m| m.area_rect(egui::Id::unique("trebuchet-dialog"))).map_or(0.0, |r| r.height());
        }
        height
    }

    fn headless() -> (egui::Context, Dialogs) {
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let dialogs = Dialogs::new(ctx.clone());
        (ctx, dialogs)
    }

    fn push_stop(dialogs: &Dialogs) {
        let request = DelayRequest::stop(Lang::De, 0);
        let (title, text, custom) = (request.title.clone(), request.text.clone(), request.custom_minutes);
        dialogs.push(title, text, Body::Delay { request, custom, reply: None });
    }

    // The countdown dialog took the height of a taller dialog before it and could not shrink any more (its buttons
    // were centred in all the height left), up to taller than the window.
    #[test]
    fn a_dialog_is_as_tall_as_its_content_even_after_a_taller_one() {
        let size = vec2(1000.0, 1000.0);
        let (ctx, dialogs) = headless();
        push_stop(&dialogs);
        let alone = dialog_height(&ctx, &dialogs, size, 5);
        assert!(alone > 200.0 && alone < 450.0, "{alone}");

        let (ctx, dialogs) = headless();
        let items: Vec<String> = (0..60).map(|i| format!("Liste {i}")).collect();
        dialogs.push("Liste", "Welche?", Body::List { items, selected: 0, reply: None });
        let tall = dialog_height(&ctx, &dialogs, size, 5);
        assert!(tall > alone + 40.0, "{tall} / {alone}");
        dialogs.queue.lock().unwrap().pop_front();
        push_stop(&dialogs);
        assert_eq!(dialog_height(&ctx, &dialogs, size, 30), alone);
    }

    #[test]
    fn a_dialog_never_gets_taller_than_the_window() {
        let (ctx, dialogs) = headless();
        dialogs.push("Fehler", "Ein langer Text. ".repeat(400), Body::Message { error: true, reply: None });
        for height in [640.0, 420.0] {
            let drawn = dialog_height(&ctx, &dialogs, vec2(960.0, height), 5);
            assert!(drawn <= height, "{drawn} in a window {height} high");
        }
    }

    // The update dialog stayed at egui's default area height (400): the notes filled it and the "Install" button was
    // only reachable by scrolling, in any window size.
    #[test]
    fn the_update_dialog_grows_so_its_buttons_stay_in_view() {
        let (ctx, dialogs) = headless();
        let notes = "- Ein Punkt der Notizen\n".repeat(30);
        dialogs.push("Neue Version", "", Body::Update { notes, reply: None });
        let tall = dialog_height(&ctx, &dialogs, vec2(960.0, 1000.0), 5);
        // Title, the notes at their 320 and the buttons: more than the default area.
        assert!(tall > 450.0, "{tall}");
        for height in [640.0, 420.0] {
            let drawn = dialog_height(&ctx, &dialogs, vec2(960.0, height), 5);
            assert!(drawn <= height, "{drawn} in a window {height} high");
        }
    }

    // At the start the update question holds the servers for 10 minutes only; then it counts as "Later" and the
    // dialog must not stay open over the panels.
    #[test]
    fn an_update_question_nobody_waits_for_any_more_closes() {
        let (ctx, dialogs) = headless();
        let (reply, asker) = oneshot::channel();
        dialogs.push("Neue Version", "", Body::Update { notes: String::new(), reply: Some(reply) });
        assert!(dialog_height(&ctx, &dialogs, vec2(960.0, 800.0), 2) > 0.0, "shown while asked");
        drop(asker);
        dialog_height(&ctx, &dialogs, vec2(960.0, 800.0), 1);
        assert!(dialogs.queue.lock().unwrap().is_empty(), "closed once the answer is no longer awaited");
    }

    #[test]
    fn minutes_and_hours() {
        assert_eq!(format_minutes(Lang::En, 90), "90 min");
        assert_eq!(format_minutes(Lang::En, 120), "2 h");
        assert_eq!(format_minutes(Lang::De, 60), "1 Std.");
    }
}
