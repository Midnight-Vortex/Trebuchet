//! The panels of the window. They work on the files of this PC (sample data with `--demo`); Dashboard and Consoles
//! show sample data until the launcher is connected.

pub mod console;
pub mod dashboard;
pub mod discord_bot;
pub mod game_saves;
pub mod migration;
pub mod mods;
mod sequence_editor;
pub mod server_network;
pub mod server_saves;
mod settings;
mod sync;
pub mod toolbox;

use crate::app::{AppState, PanelId};
use egui::Ui;

pub fn show(ui: &mut Ui, s: &mut AppState) {
    match s.panel {
        PanelId::Dashboard => dashboard::show(ui, s),
        PanelId::Mods => mods::show(ui, s),
        PanelId::Consoles => console::show(ui, s),
        PanelId::Settings => settings::show(ui, s),
        PanelId::GameSaves => game_saves::show(ui, s),
        PanelId::Sync => sync::show(ui, s),
        PanelId::ServerSaves => server_saves::show(ui, s),
        PanelId::DiscordBot => discord_bot::show(ui, s),
        PanelId::Toolbox => toolbox::show(ui, s),
    }
}
