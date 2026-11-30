//! The panels of the window. Settings, Game Saves and Server Saves work on the files of this PC; Dashboard, Mods and
//! Consoles show sample data until the launcher is connected; the other panels show what they will hold.

mod console;
pub mod dashboard;
pub mod game_saves;
pub mod migration;
mod mods;
mod sequence_editor;
pub mod server_saves;
mod settings;

use crate::app::{AppState, PanelId};
use crate::i18n::LangExt;
use crate::widgets::empty_state;
use egui::Ui;

pub fn show(ui: &mut Ui, s: &mut AppState) {
    let l = s.lang;
    match s.panel {
        PanelId::Dashboard => dashboard::show(ui, s),
        PanelId::Mods => mods::show(ui, s),
        PanelId::Consoles => console::show(ui, s),
        PanelId::Settings => settings::show(ui, s),
        PanelId::GameSaves => game_saves::show(ui, s),
        PanelId::Sync => empty_state(
            ui,
            PanelId::Sync.icon(),
            l.t("Synchronisieren", "Synchronize"),
            l.t(
                "Mod-Listen und Verbindungen von einer Steam-Sammlung oder Adresse.",
                "Mod lists and connections from a Steam collection or URL.",
            ),
            &[
                l.t("Steam-Sammlung oder JSON-Adresse (max. 10 MB)", "Steam collection or JSON URL (max 10 MB)"),
                l.t("Nur lesen: Reihenfolge bleibt erhalten", "Read-only: order is kept"),
                l.t("Als Mod-Liste für Spiel und Server wählbar", "Selectable as mod list for game and servers"),
            ],
        ),
        PanelId::ServerSaves => server_saves::show(ui, s),
        PanelId::DiscordBot => empty_state(
            ui,
            PanelId::DiscordBot.icon(),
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
        ),
        PanelId::Toolbox => empty_state(
            ui,
            PanelId::Toolbox.icon(),
            l.t("Werkzeugkiste", "Toolbox"),
            l.t("Aufräumen, was keiner mehr braucht.", "Clean up what nobody needs any more."),
            &[l.t(
                "Unbenutzte Mods entfernen (in keiner Liste, keinem Sync)",
                "Remove unused mods (in no list, no sync)",
            )],
        ),
    }
}
