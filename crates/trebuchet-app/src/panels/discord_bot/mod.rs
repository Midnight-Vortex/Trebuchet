//! The Discord bot panel (port of `DiscordBotPanel`, `Templates/DiscordBotPanel.axaml`, `ViewModels/DiscordBot/*` and
//! `Services/DiscordBotHost.cs`): the settings of the bot of this edition, the token and the webhooks, the status with
//! Start, Stop and Reconnect, the security check, the audit log and the setup help.
//!
//! The rules of the bot live in `trebuchet-discord`; this folder only edits its settings and owns the running bot:
//!
//! - [`editor`]: the copy of the settings the panel edits; Save writes nothing that is not valid.
//! - [`secret`]: the write-only token and webhooks. [`settings_file`]: the settings file, unreadable ones included.
//! - [`host`]: the bot of the window. It needs the launcher ([`BotLauncher`], given with [`connect_launcher`]); until
//!   then everything can be edited and checked, the bot does not start.
//! - [`texts`], [`rows`]: texts and rows without egui; [`panel`]: the state and logic; [`view`], [`help`]: on screen.
//!
//! With sample data (`AppState::sample`) nothing is read or written: a connected sample bot is shown.

mod editor;
mod help;
mod host;
mod panel;
mod rows;
mod sample;
mod secret;
mod settings_file;
mod texts;
mod view;

pub use host::{BotLauncher, DiscordBotHost};

use crate::app::AppState;
use egui::Ui;
use panel::Panel;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use trebuchet_core::GameEdition;

/// How long the bot may take to log out when Trebuchet exits.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

/// What the panel keeps between frames: loaded when it is first shown or the launcher is connected.
#[derive(Default)]
pub struct DiscordBotView {
    panel: Option<Panel>,
}

impl DiscordBotView {
    /// The panel of the settings of `edition` in `config_dir` (sample data: in memory).
    fn ensure(&mut self, edition: GameEdition, config_dir: &Path, sample: bool) -> &mut Panel {
        self.panel.get_or_insert_with(|| {
            if sample {
                Panel::sample()
            } else {
                let log_dir = trebuchet_support::logging::default_log_dir().unwrap_or_else(|| config_dir.join("logs"));
                Panel::load(edition, config_dir, &log_dir)
            }
        })
    }

    /// The bot of the window, once the launcher is connected.
    pub fn host(&self) -> Option<&Arc<DiscordBotHost>> {
        self.panel.as_ref()?.host.as_ref()
    }

    /// A newer Trebuchet is offered: one line in the audit channel of the bot, when the bot exists and a channel is set.
    pub fn post_trebuchet_update(&self, version: &str, running: &str) {
        if let Some(service) = self.host().and_then(|host| host.created_service()) {
            service.post_trebuchet_update(version, running);
        }
    }

    /// Trebuchet exits: the bot logs out first, waiting a few seconds at most; the servers keep running. Safe to call
    /// twice. Call it from the window thread (`on_exit`), before the launcher is dropped.
    pub fn shutdown(&self) {
        if let Some(host) = self.host() {
            host.shutdown(SHUTDOWN_TIMEOUT);
        }
    }
}

/// Gives the bot its launcher and starts it with Trebuchet when that is switched on (`StartPanel`, never awaited:
/// Discord being slow or down must not hold up the start of Trebuchet). Call it once, when the launcher exists. Sample
/// data never runs a bot.
pub fn connect_launcher(s: &mut AppState, launcher: BotLauncher) {
    if s.sample {
        return;
    }
    let rt = s.rt.clone();
    let panel = s.discord.ensure(s.edition, &s.store.config_dir, s.sample);
    if panel.host.is_some() {
        return;
    }
    let factory = host::real_bot(&panel.settings, panel.audit.clone(), launcher, rt.clone());
    let host = Arc::new(DiscordBotHost::new(panel.settings.clone(), factory, rt.clone()));
    panel.host = Some(host.clone());
    rt.spawn(async move { host.auto_start().await });
}

pub fn show(ui: &mut Ui, s: &mut AppState) {
    let (l, dialogs, rt, instance_count) = (s.lang, s.dialogs.clone(), s.rt.clone(), s.instance_count());
    let panel = s.discord.ensure(s.edition, &s.store.config_dir, s.sample);
    let env = view::Env { l, dialogs, rt, ctx: ui.ctx().clone(), events: panel.events.0.clone(), instance_count };
    view::show(ui, panel, &env);
    windows(ui.ctx(), panel, l);
}

/// The windows of the panel that stay open while other panels are shown (the setup help). Call it once per frame;
/// it draws at most once per frame, so the panel may call it too.
pub fn show_windows(ctx: &egui::Context, s: &mut AppState) {
    let l = s.lang;
    if let Some(panel) = s.discord.panel.as_mut() {
        windows(ctx, panel, l);
    }
}

fn windows(ctx: &egui::Context, panel: &mut Panel, l: crate::i18n::Lang) {
    let frame = ctx.cumulative_frame_nr();
    if !panel.help_open || panel.help_pass == Some(frame) {
        return;
    }
    // A window that was not drawn in the last frame is gone (another panel was shown and nobody drew it).
    if panel.help_pass.is_some_and(|last| frame > last + 1) {
        panel.help_open = false;
        panel.help_pass = None;
        return;
    }
    panel.help_pass = Some(frame);
    help::show(ctx, l, &mut panel.help_open);
}
