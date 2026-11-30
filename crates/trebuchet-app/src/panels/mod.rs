//! The panels of the window. Dashboard, Mods, Consoles and Settings show the design with sample data; the other
//! panels show what they will hold (from docs/rust-port/FEATURE-INVENTORY.md) until they are built in phase 5.

mod console;
pub mod dashboard;
mod mods;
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
        PanelId::GameSaves => empty_state(
            ui,
            PanelId::GameSaves.icon(),
            l.t("Spiel-Speicherstände", "Game saves"),
            l.t("Jedes Profil ist ein eigener Saved-Ordner des Spiels.", "Every profile is a Saved folder of its own."),
            &[
                l.t("Konsolen-Taste, Hintergrundton, Intro überspringen", "Console key, background sound, skip intro"),
                l.t(
                    "Alle Kerne, Mods an Ort und Stelle (Enhanced), Priorität, CPU-Affinität",
                    "All cores, mount mods in place (Enhanced), priority, CPU affinity",
                ),
                l.t("Ultra-Anisotropie, Texturspeicher, Log-Filter", "Ultra anisotropy, texture pool, log filters"),
                l.t("Server-Verbindungen zum direkten Beitreten", "Server connections to join directly"),
            ],
        ),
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
        PanelId::ServerSaves => empty_state(
            ui,
            PanelId::ServerSaves.icon(),
            l.t("Server-Speicherstände", "Server saves"),
            l.t(
                "Welt, Neustarts, Warnungen, Backups und Automatik je Save.",
                "World, restarts, warnings, backups and automation per save.",
            ),
            &[
                l.t(
                    "Tägliche Neustarts mit Warnungen, früher wenn leer",
                    "Daily restarts with warnings, earlier when empty",
                ),
                l.t("Start- und Stopp-Sequenzen", "Starting and stopping sequences"),
                l.t("Backups, Skripte, RCon, Discord-Webhooks", "Backups, scripts, RCon, Discord webhooks"),
                l.t("Ports, MultiHome, Anti-Cheat, Thrall-Distanz", "Ports, MultiHome, anti-cheat, thrall distance"),
            ],
        ),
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
