//! The sequence editor (`SequenceEditor` window, `SequenceViewModel` and the action views): the actions of the
//! starting or stopping sequence of the selected server save, in order, each with its settings; add, remove and move
//! actions. Every change is saved into the save at once, as the original does. The original opened a window per
//! sequence; here the editor takes the place of the save's settings until it is closed.

use crate::app::AppState;
use crate::fields::{self, Field};
use crate::i18n::{Lang, LangExt};
use crate::theme::{self, Palette};
use crate::widgets::{self, Kind, Tone};
use egui::{RichText, Ui};
use egui_phosphor::regular as icon;
use std::time::Duration;
use trebuchet_data::sequence::{
    BackupServerAction, BroadcastAction, DiscordWebhookAction, ExecuteProcessAction, RConCommandAction,
    REST_HTTP_METHODS, RestRequestAction, WaitAction, WaitOfflineAction, WaitOnlineAction,
};
use trebuchet_data::{SequenceAction, TimeSpan};

/// The action types the editor offers, as (discriminator, resource key), sorted by their label like the original.
const TYPES: [(&str, &str); 10] = [
    ("BackupServer", "SequenceActionBackupServerData"),
    ("Broadcast", "SequenceActionBroadcast"),
    ("DiscordWebhook", "SequenceActionDiscordWebHook"),
    ("ExecuteProcess", "SequenceActionExecuteProcess"),
    ("RConCommand", "SequenceActionRConCommand"),
    ("RestRequest", "SequenceActionSendRESTQuery"),
    ("Wait", "SequenceActionWait"),
    ("WaitOffline", "SequenceActionWaitOffline"),
    ("WaitOnline", "SequenceActionWaitOnline"),
    ("MainAction", "SequenceMainAction"),
];

fn key_of(action: &SequenceAction) -> &'static str {
    let discriminator = action.discriminator();
    TYPES.iter().find(|(d, _)| *d == discriminator).map_or("SequenceMainAction", |(_, key)| key)
}

pub fn show(ui: &mut Ui, s: &mut AppState, starting: bool) {
    let l = s.lang;
    let p = Palette::current(ui.ctx());
    let title = if starting { l.tr("SettingServerStartingSequence") } else { l.tr("SettingServerStoppingSequence") };
    ui.horizontal(|ui| {
        if widgets::button(ui, Kind::Secondary, Some(icon::ARROW_LEFT), l.t("Zurück", "Back")).clicked() {
            s.server_view.sequence = None;
        }
        ui.add_space(8.0);
        ui.label(
            RichText::new(format!("{} · {title}", l.tr("SequenceEditor"))).font(theme::semibold(17.0)).color(p.text),
        );
    });
    ui.add_space(12.0);
    let Some(profile) = s.server_saves.profile.as_mut() else { return };
    let sequence = if starting { &mut profile.starting_sequence } else { &mut profile.stopping_sequence };
    let mut changed = false;
    let mut remove = None;
    let mut swap = None;
    let count = sequence.actions.len();
    if count == 0 {
        widgets::card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(l.t(
                    "Leer: der Server startet bzw. stoppt einfach. Mit Aktionen ersetzt die Sequenz das einfache Starten oder Stoppen; „Hauptaktion“ ist der Start oder Stopp selbst.",
                    "Empty: the server simply starts or stops. With actions the sequence replaces the plain start or stop; the main action is the start or stop itself.",
                ))
                .color(p.text_muted),
            );
        });
        ui.add_space(12.0);
    }
    for (i, action) in sequence.actions.iter_mut().enumerate() {
        let key = key_of(action);
        widgets::card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                widgets::chip(ui, Tone::Accent, &format!("{}", i + 1));
                ui.label(RichText::new(l.tr(key)).font(theme::semibold(15.0)).color(p.text));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::icon_button(ui, icon::TRASH, l.tr("Delete")).clicked() {
                        remove = Some(i);
                    }
                    ui.add_enabled_ui(i + 1 < count, |ui| {
                        if widgets::icon_button(ui, icon::ARROW_DOWN, l.t("Nach unten", "Move down")).clicked() {
                            swap = Some((i, i + 1));
                        }
                    });
                    ui.add_enabled_ui(i > 0, |ui| {
                        if widgets::icon_button(ui, icon::ARROW_UP, l.t("Nach oben", "Move up")).clicked() {
                            swap = Some((i - 1, i));
                        }
                    });
                });
            });
            let text_key = format!("{key}Text");
            if trebuchet_i18n::has(trebuchet_i18n::Lang::En, &text_key) {
                ui.label(RichText::new(l.tr(&text_key)).font(theme::regular(12.0)).color(p.text_muted));
            }
            ui.spacing_mut().item_spacing.y = 0.0;
            changed |= action_fields(ui, l, action);
        });
        ui.add_space(10.0);
    }
    if let Some(i) = remove {
        sequence.actions.remove(i);
        changed = true;
    }
    if let Some((a, b)) = swap {
        sequence.actions.swap(a, b);
        changed = true;
    }
    // Add an action (`SequenceView`: the button opens the list of the types).
    let mut labelled: Vec<(&str, &str)> = TYPES.iter().map(|(d, key)| (*d, l.tr(key))).collect();
    labelled.sort_by_key(|(_, label)| label.to_lowercase());
    ui.horizontal(|ui| {
        ui.menu_button(RichText::new(format!("{}  {}", icon::PLUS, l.t("Aktion hinzufügen", "Add an action"))), |ui| {
            for (discriminator, label) in &labelled {
                if ui.button(*label).clicked()
                    && let Some(action) = SequenceAction::new_default(discriminator)
                {
                    sequence.actions.push(action);
                    changed = true;
                    ui.close();
                }
            }
        });
    });
    if changed {
        s.server_saves.save();
    }
}

/// The settings of one action (the `SequenceAction…View` templates).
fn action_fields(ui: &mut Ui, l: Lang, action: &mut SequenceAction) -> bool {
    let mut changed = false;
    match action {
        SequenceAction::BackupServer(BackupServerAction { cancel_on_failure, max_age }) => {
            changed |= span(ui, l, l.tr("MaxAge"), max_age, None);
            changed |= toggle(ui, l, l.tr("CancelOnFailure"), cancel_on_failure);
        }
        SequenceAction::Broadcast(BroadcastAction { message, send_rcon, send_discord, cancel_on_failure }) => {
            changed |=
                fields::multiline(ui, l, Field::new(l.tr("BroadcastMessage")).text(l.tr("MacroHint")), message, "");
            changed |= toggle(ui, l, l.tr("BroadcastSendRCon"), send_rcon);
            changed |= toggle(ui, l, l.tr("BroadcastSendDiscord"), send_discord);
            changed |= toggle(ui, l, l.tr("CancelOnFailure"), cancel_on_failure);
        }
        SequenceAction::DiscordWebhook(DiscordWebhookAction { message, discord_web_hook, cancel_on_failure }) => {
            changed |= fields::text(ui, l, Field::new(l.tr("WebHookUrl")), discord_web_hook, "", false);
            changed |= fields::multiline(ui, l, Field::new(l.tr("Message")), message, "");
            changed |= toggle(ui, l, l.tr("CancelOnFailure"), cancel_on_failure);
        }
        SequenceAction::ExecuteProcess(ExecuteProcessAction {
            filename,
            arguments,
            wait_for_process_to_exit,
            cancel_if_exit_code_is_error,
            create_no_window,
            use_shell_execute,
            cancel_on_failure,
        }) => {
            changed |= fields::file(ui, l, Field::new(l.tr("ProcessFilename")), filename, "", ("*", &["*"]));
            changed |= fields::text(ui, l, Field::new(l.tr("Arguments")), arguments, "", false);
            changed |= toggle(ui, l, l.tr("WaitProcessToExit"), wait_for_process_to_exit);
            changed |= toggle(ui, l, l.tr("CancelIfErrorCode"), cancel_if_exit_code_is_error);
            changed |= toggle(ui, l, l.tr("CreateNoWindow"), create_no_window);
            changed |= toggle(ui, l, l.tr("UseShellExecute"), use_shell_execute);
            changed |= toggle(ui, l, l.tr("CancelOnFailure"), cancel_on_failure);
        }
        SequenceAction::RConCommand(RConCommandAction { rcon_command, cancel_on_failure }) => {
            changed |= fields::text(ui, l, Field::new(l.tr("Command")), rcon_command, "", false);
            changed |= toggle(ui, l, l.tr("CancelOnFailure"), cancel_on_failure);
        }
        SequenceAction::RestRequest(RestRequestAction {
            cancel_on_failure,
            url,
            http_method,
            body,
            headers,
            time_out,
        }) => {
            changed |= fields::text(ui, l, Field::new(l.tr("RequestUrl")), url, "", false);
            let mut method = (*http_method).clamp(0, REST_HTTP_METHODS.len() as i32 - 1) as usize;
            if fields::combo(ui, l, Field::new(l.tr("HttpMethod")), &mut method, &REST_HTTP_METHODS, 0) {
                *http_method = method as i32;
                changed = true;
            }
            changed |= fields::multiline(ui, l, Field::new(l.tr("RequestHeaders")), headers, "");
            changed |= fields::multiline(ui, l, Field::new(l.tr("RequestBody")), body, "");
            changed |= span(ui, l, l.tr("RequestTimeout"), time_out, RestRequestAction::MAX_TIME_OUT.to_duration());
            changed |= toggle(ui, l, l.tr("CancelOnFailure"), cancel_on_failure);
        }
        SequenceAction::Wait(WaitAction { wait_time, skip_if_no_players }) => {
            changed |= span(ui, l, l.tr("WaitTime"), wait_time, None);
            changed |= toggle(ui, l, l.tr("SkipWaitIfNoPlayers"), skip_if_no_players);
        }
        SequenceAction::WaitOffline(WaitOfflineAction { cancel_on_failure, time_out })
        | SequenceAction::WaitOnline(WaitOnlineAction { cancel_on_failure, time_out }) => {
            changed |= span(ui, l, l.tr("RequestTimeout"), time_out, None);
            changed |= toggle(ui, l, l.tr("CancelOnFailure"), cancel_on_failure);
        }
        SequenceAction::MainAction(_) => {}
    }
    changed
}

fn toggle(ui: &mut Ui, l: Lang, title: &str, value: &mut bool) -> bool {
    let default = *value;
    fields::toggle(ui, l, Field::new(title), value, default)
}

/// A duration of an action (`TimeSpan`), at most `max`.
fn span(ui: &mut Ui, l: Lang, title: &str, value: &mut TimeSpan, max: Option<Duration>) -> bool {
    let mut d = value.to_duration().unwrap_or_default();
    let default = d;
    if !fields::duration(ui, l, Field::new(title), &mut d, default) {
        return false;
    }
    if let Some(max) = max {
        d = d.min(max);
    }
    *value = TimeSpan::from_duration(d);
    true
}
