//! The Discord bot panel (`DiscordBotPanel`, `ViewModels/DiscordBot/*`): settings of the bot of this edition, token
//! and webhooks, status and security check, help. Built in this folder only.

use crate::app::AppState;
use crate::i18n::LangExt;
use crate::widgets::empty_state;
use egui::Ui;

/// What the panel keeps between frames.
#[derive(Default)]
pub struct DiscordBotView {}

pub fn show(ui: &mut Ui, s: &mut AppState) {
    let l = s.lang;
    let _view: &mut DiscordBotView = &mut s.discord;
    empty_state(
        ui,
        crate::app::PanelId::DiscordBot.icon(),
        "Discord-Bot",
        l.t(
            "Neustarts verschieben, Server steuern, Spieler informieren.",
            "Postpone restarts, control servers, inform players.",
        ),
        &[
            l.t("Statusnachricht mit Buttons im Admin-Kanal", "Status message with buttons in the admin channel"),
            l.t("Rechte über Nutzer und Rollen, fail-closed", "Rights by users and roles, fail-closed"),
            l.t("Audit-, Community- und Mod-Update-Log", "Audit, community and mod update log"),
        ],
    );
}
