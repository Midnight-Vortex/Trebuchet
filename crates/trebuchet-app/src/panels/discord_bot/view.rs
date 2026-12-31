//! The panel on screen (port of `Templates/DiscordBotPanel.axaml`): Save and Revert, status, security, connection,
//! community log, mod updates, servers, commands and the audit log, as cards of setting rows.

use super::editor::{BotLimitRange, format_id, join_choices, limits};
use super::host::{DiscordBotHost, HostError};
use super::panel::{Panel, PanelEvent, SaveOutcome, SecretSlot};
use super::rows::{self, BotIdList, StatusView};
use super::secret::SecretOutcome;
use super::texts;
use crate::dialogs::Dialogs;
use crate::fields::{self, Field, section};
use crate::i18n::{Lang, LangExt};
use crate::theme::{self, Palette};
use crate::widgets::{self, Kind, Tone};
use egui::{Align, Align2, CornerRadius, Frame, Key, Layout, Margin, RichText, Stroke, Ui, vec2};
use egui_phosphor::regular as icon;
use std::future::Future;
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::Duration;
use trebuchet_discord::token::redactor;
use trebuchet_discord::{DiscordBotConfig, DiscordBotState};

/// The security check gives up after this long (`CheckTimeout`).
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);

/// What the panel needs of the window for its flows.
pub struct Env {
    pub l: Lang,
    pub dialogs: Dialogs,
    pub rt: tokio::runtime::Handle,
    pub ctx: egui::Context,
    pub events: Sender<PanelEvent>,
    pub instance_count: usize,
}

impl Env {
    /// An error dialog; the message is cleaned of secrets first (`ShowErrorAsync`).
    fn error(&self, message: impl Into<String>) {
        let (dialogs, title, text) = (self.dialogs.clone(), self.l.tr("Error"), redactor::redact_str(&message.into()));
        self.rt.spawn(async move { dialogs.error(title, text).await });
    }

    /// Asks first; `then` reaches the panel only on yes.
    fn confirm(&self, title: &str, text: String, confirm: &str, danger: bool, then: PanelEvent) {
        let (dialogs, events, ctx) = (self.dialogs.clone(), self.events.clone(), self.ctx.clone());
        let (title, confirm) = (title.to_owned(), confirm.to_owned());
        self.rt.spawn(async move {
            let yes = if danger {
                dialogs.confirm_danger(title, text, confirm).await
            } else {
                dialogs.confirm(title, text, confirm).await
            };
            if yes {
                let _ = events.send(then);
                ctx.request_repaint();
            }
        });
    }

    /// A call of the host on the runtime: Discord never holds up the window. A failure is shown.
    fn run<F, Fut>(&self, host: &Arc<DiscordBotHost>, what: &'static str, call: F)
    where
        F: FnOnce(Arc<DiscordBotHost>) -> Fut + Send + 'static,
        Fut: Future<Output = Result<(), HostError>> + Send + 'static,
    {
        let (host, dialogs, ctx, l) = (host.clone(), self.dialogs.clone(), self.ctx.clone(), self.l);
        self.rt.spawn(async move {
            if let Err(error) = call(host).await {
                tracing::error!("{what} the Discord bot failed: {error:?}");
                dialogs.error(l.tr("Error"), host_error(l, error)).await;
            }
            ctx.request_repaint();
        });
    }
}

fn host_error(l: Lang, error: HostError) -> &'static str {
    match error {
        HostError::Unavailable => l.tr("DiscordBotServiceError"),
        HostError::Timeout => l.tr("DiscordBotCheckTimeout"),
    }
}

pub fn show(ui: &mut Ui, panel: &mut Panel, env: &Env) {
    let l = env.l;
    let p = Palette::current(ui.ctx());
    // Shown again after another panel: the settings are read again unless there are unsaved edits.
    let frame = ui.ctx().cumulative_frame_nr();
    if panel.last_pass.is_none_or(|last| frame > last + 1) {
        panel.display();
    }
    panel.last_pass = Some(frame);
    panel.listen_to_audit(ui.ctx());
    while let Ok(event) = panel.events.1.try_recv() {
        panel.apply(event);
    }
    let status = panel.refresh_status();
    if panel.host.is_some() || panel.sample.is_some() || panel.checking {
        // The state, the latency and "connected since" move on.
        ui.ctx().request_repaint_after(Duration::from_secs(1));
    }

    toolbar(ui, panel, env);
    ui.add_space(14.0);
    if let Some(error) = &panel.settings.load_error {
        let text = l.tf("DiscordBotLoadError", &[error, &panel.settings.path.display()]);
        widgets::status_card(ui, p.danger, |ui| {
            ui.set_width(ui.available_width());
            icon_text(ui, icon::WARNING_OCTAGON, p.danger, &text, p.text);
        });
        ui.add_space(14.0);
    }
    if !panel.issues.is_empty() {
        widgets::status_card(ui, p.danger, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(l.tr("DiscordBotNotSaved")).font(theme::semibold(14.0)).color(p.danger));
            for issue in &panel.issues {
                ui.add(egui::Label::new(RichText::new(texts::issue(l, issue)).color(p.text)).wrap());
            }
        });
        ui.add_space(14.0);
    }

    let page = ui;
    let mut sections = fields::Sections::begin(page, "discord-bot");
    let ui = &mut sections.ui;
    status_section(ui, panel, env, &status);
    security_section(ui, panel, env);
    connection_section(ui, panel, env);
    community_section(ui, panel, env);
    mod_updates_section(ui, panel, env);
    servers_section(ui, panel, env);
    commands_section(ui, panel, env);
    audit_section(ui, panel, env);

    sections.end(page);
    let ui = page;
    if panel.editor.is_dirty() {
        // Room for the save bar below the last card.
        ui.add_space(64.0);
        save_bar(ui, panel, env);
    }
}

/// Save and Revert, the setup help (`Toolbar`): edits reach the settings only from here.
fn toolbar(ui: &mut Ui, panel: &mut Panel, env: &Env) {
    let l = env.l;
    let dirty = panel.editor.is_dirty();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let kind = if dirty { Kind::Primary } else { Kind::Secondary };
        if widgets::button_enabled(ui, kind, Some(icon::FLOPPY_DISK), l.tr("Save"), dirty && panel.can_edit).clicked() {
            save(panel, env);
        }
        if widgets::button_enabled(
            ui,
            Kind::Secondary,
            Some(icon::ARROW_COUNTER_CLOCKWISE),
            l.tr("DiscordBotRevert"),
            dirty,
        )
        .clicked()
        {
            panel.revert();
        }
        if widgets::button(ui, Kind::Ghost, Some(icon::QUESTION), l.tr("DiscordBotHelpButton")).clicked() {
            open_help(panel, &env.ctx);
        }
        if dirty {
            ui.add_space(6.0);
            widgets::pill(ui, Tone::Warning, l.tr("DiscordBotUnsaved"), false);
        }
    });
}

/// The same actions at the bottom of the window while there are unsaved edits: the toolbar may be scrolled away.
fn save_bar(ui: &mut Ui, panel: &mut Panel, env: &Env) {
    let l = env.l;
    let p = Palette::current(ui.ctx());
    egui::Area::new(egui::Id::unique("discord-bot-save-bar")).anchor(Align2::RIGHT_BOTTOM, vec2(-28.0, -24.0)).show(
        ui.ctx(),
        |ui| {
            Frame::new()
                .fill(p.raised)
                .stroke(Stroke::new(1.0, p.border_strong))
                .corner_radius(CornerRadius::same(14))
                .inner_margin(Margin::symmetric(14, 10))
                .shadow(widgets::shadow_or_none(p.card_shadow))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        widgets::pill(ui, Tone::Warning, l.tr("DiscordBotUnsaved"), false);
                        if widgets::button(
                            ui,
                            Kind::Ghost,
                            Some(icon::ARROW_COUNTER_CLOCKWISE),
                            l.tr("DiscordBotRevert"),
                        )
                        .clicked()
                        {
                            panel.revert();
                        }
                        if widgets::button_enabled(
                            ui,
                            Kind::Primary,
                            Some(icon::FLOPPY_DISK),
                            l.tr("Save"),
                            panel.can_edit,
                        )
                        .clicked()
                        {
                            save(panel, env);
                        }
                    });
                });
        },
    );
}

fn save(panel: &mut Panel, env: &Env) {
    match panel.save() {
        SaveOutcome::Saved => {
            if let Some(host) = &panel.host {
                env.run(host, "Applying the settings to", |h| async move { h.apply_settings().await });
            }
        }
        SaveOutcome::Refused => {}
        SaveOutcome::Failed(error) => env.error(error),
    }
}

/// Opens the setup help, or brings it to the front when it is open (one at a time).
fn open_help(panel: &mut Panel, ctx: &egui::Context) {
    if panel.help_open {
        let id = super::help::viewport_id();
        ctx.send_viewport_cmd_to(id, egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd_to(id, egui::ViewportCommand::Focus);
        return;
    }
    panel.help_open = true;
    panel.help_pass = None;
}

// ---------------------------------------------------------------------------------------------------------------
// (a) Status

fn status_section(ui: &mut Ui, panel: &mut Panel, env: &Env, status: &StatusView) {
    let l = env.l;
    let p = Palette::current(ui.ctx());
    section(ui, icon::ROBOT, Tone::Accent, l.tr("DiscordBotSectionStatus"), |ui| {
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(32.0, 10.0);
            widgets::field(ui, l.tr("DiscordBotStatusState"), |ui| {
                widgets::pill(ui, status.tone(), texts::state(l, status.state), status.is_transitioning());
            });
            let latency = status.latency_ms.map(|ms| l.tf("DiscordBotLatencyValue", &[&ms]));
            let since = status
                .connected_since
                .map(|t| rows::format_since(l, t, rows::now_seconds(), rows::local_offset_seconds()));
            for (label, value) in [
                (l.tr("DiscordBotStatusBot"), status.bot_name.as_str()),
                (l.tr("DiscordBotStatusServer"), status.guild_name.as_str()),
                (l.tr("DiscordBotStatusLatency"), latency.as_deref().unwrap_or(rows::DASH)),
                (l.tr("DiscordBotStatusSince"), since.as_deref().unwrap_or(rows::DASH)),
            ] {
                // A value that does not fit beside the others starts the next row instead of breaking letter by letter.
                let width = |text: String, font| ui.painter().layout_no_wrap(text, font, p.text).size().x;
                // The label is in capitals, spaced a little wider (`widgets::caps`).
                let caps = width(label.to_uppercase(), theme::semibold(10.5)) + label.chars().count() as f32;
                if ui.available_size_before_wrap().x < width(value.to_owned(), theme::semibold(14.0)).max(caps) {
                    ui.end_row();
                }
                widgets::field(ui, label, |ui| {
                    ui.add_space(3.0);
                    ui.label(RichText::new(value).font(theme::semibold(14.0)).color(p.text));
                });
            }
        });
        ui.add_space(10.0);
        let problem = texts::problem(l, status.problem);
        if !problem.is_empty() {
            icon_text(ui, icon::WARNING_CIRCLE, p.danger, problem, p.danger);
        }
        for issue in &status.issues {
            ui.horizontal(|ui| {
                ui.add_space(24.0);
                ui.add(egui::Label::new(RichText::new(texts::issue(l, issue)).color(p.danger)).wrap());
            });
        }
        let host = panel.host.clone();
        if host.as_ref().is_some_and(|h| h.auto_start_skipped()) && status.state != DiscordBotState::Connected {
            icon_text(ui, icon::WARNING, p.warning, l.tr("DiscordBotAutoStartSkipped"), p.warning);
        }
        if host.as_ref().is_some_and(|h| h.creation_failed()) {
            icon_text(ui, icon::X_CIRCLE, p.danger, l.tr("DiscordBotServiceError"), p.danger);
        }
        if host.is_none() && panel.sample.is_none() {
            icon_text(ui, icon::INFO, p.info, launcher_missing(l), p.text_muted);
        }
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let start =
                widgets::button_enabled(ui, Kind::Primary, Some(icon::PLAY), l.tr("DiscordBotStart"), status.can_start);
            let start =
                if host.is_none() && panel.sample.is_none() { start.on_hover_text(launcher_missing(l)) } else { start };
            if start.clicked() {
                if let Some(host) = &host {
                    tracing::info!("Starting the Discord bot");
                    env.run(host, "Starting", |h| async move { h.start().await });
                }
                panel.sample_state(true);
            }
            if widgets::button_enabled(ui, Kind::Secondary, Some(icon::STOP), l.tr("DiscordBotStop"), status.can_stop)
                .clicked()
            {
                if let Some(host) = &host {
                    tracing::info!("Stopping the Discord bot");
                    env.run(host, "Stopping", |h| async move { h.stop().await });
                }
                panel.sample_state(false);
            }
            if widgets::button_enabled(
                ui,
                Kind::Secondary,
                Some(icon::ARROWS_CLOCKWISE),
                l.tr("DiscordBotReconnect"),
                status.can_reconnect,
            )
            .clicked()
            {
                panel.token_hint = false;
                if let Some(host) = &host {
                    tracing::info!("Reconnecting the Discord bot");
                    env.run(host, "Reconnecting", |h| async move { h.reconnect().await });
                }
                panel.sample_state(true);
            }
        });
        if panel.editor.is_dirty() {
            ui.add_space(6.0);
            muted(ui, l.tr("DiscordBotUsesSavedSettings"));
        }
        ui.add_space(6.0);
        let mut auto_start = panel.editor.auto_start;
        if fields::toggle(ui, l, f(l, "DiscordBotAutoStart", panel.can_edit), &mut auto_start, false) && panel.can_edit
        {
            panel.editor.auto_start = auto_start;
            panel.edited();
        }
    });
}

fn launcher_missing(l: Lang) -> &'static str {
    l.t(
        "Der Bot startet, sobald Trebuchet seine Server steuert. Bis dahin lassen sich alle Einstellungen bearbeiten und prüfen.",
        "The bot starts once Trebuchet controls its servers. Until then every setting can be edited and checked.",
    )
}

// ---------------------------------------------------------------------------------------------------------------
// (b) Security

fn security_section(ui: &mut Ui, panel: &mut Panel, env: &Env) {
    let l = env.l;
    let p = Palette::current(ui.ctx());
    let defaults = DiscordBotConfig::default();
    let can_edit = panel.can_edit;
    section(ui, icon::SHIELD_CHECK, Tone::Warning, l.tr("DiscordBotSectionSecurity"), |ui| {
        ui.add_space(6.0);
        callout(
            ui,
            Tone::Warning,
            icon::SHIELD_WARNING,
            Some(l.tr("DiscordBotSecurityNotice")),
            l.tr("DiscordBotSecurityNoticeText"),
        );
        ui.add_space(4.0);

        // Super admin: required, never removed, replaced only with a confirmation.
        fields::custom(ui, l, f(l, "DiscordBotSuperAdmin", true), true, |ui| {
            ui.vertical(|ui| {
                if panel.super_admin.editing {
                    ui.horizontal(|ui| {
                        let input = ui.add(
                            egui::TextEdit::singleline(&mut panel.super_admin.input)
                                .hint_text(RichText::new(l.tr("DiscordBotIdWatermark")).color(p.text_faint))
                                .desired_width(260.0)
                                .margin(Margin::symmetric(10, 7)),
                        );
                        if input.changed() {
                            panel.super_admin.input_changed();
                        }
                        let enter = input.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        if widgets::button(ui, Kind::Primary, Some(icon::CHECK), l.tr("DiscordBotApply")).clicked()
                            || enter
                        {
                            apply_super_admin(panel, env);
                        }
                        if widgets::button(ui, Kind::Ghost, None, l.tr("Cancel")).clicked() {
                            panel.super_admin.cancel();
                        }
                    });
                } else {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(icon::LOCK).color(p.text_muted)).on_hover_text(l.tr("DiscordBotLocked"));
                        let id = panel.editor.super_admin_user_id();
                        let text = if id == 0 { l.tr("DiscordBotSuperAdminNotSet").to_owned() } else { id.to_string() };
                        ui.label(RichText::new(text).font(theme::semibold(14.0)).color(p.text));
                        ui.add_space(8.0);
                        if can_edit
                            && widgets::button(ui, Kind::Secondary, Some(icon::PENCIL_SIMPLE), l.tr("Change")).clicked()
                        {
                            panel.super_admin.begin(can_edit);
                        }
                    });
                }
                if let Some(error) = panel.super_admin.error {
                    error_text(ui, texts::id_input(l, error));
                }
            });
            false
        });

        if id_list(ui, l, &mut panel.users, &mut panel.editor, can_edit, "DiscordBotUsers") {
            panel.edited();
        }
        if id_list(ui, l, &mut panel.roles, &mut panel.editor, can_edit, "DiscordBotRoles") {
            panel.edited();
        }

        // Admin channel: Discord can only narrow it, widening is only possible here.
        let channels = panel.editor.admin_channel_ids().to_vec();
        let pending = panel.editor.clear_admin_channel_pending();
        let mut clear = false;
        fields::custom(ui, l, f(l, "DiscordBotAdminChannel", true), true, |ui| {
            ui.label(RichText::new(icon::HASH).color(p.text_muted));
            let text = if channels.is_empty() {
                l.tr("DiscordBotAdminChannelAll").to_owned()
            } else if pending {
                l.tr("DiscordBotAdminChannelAllPending").to_owned()
            } else {
                channels.iter().map(u64::to_string).collect::<Vec<_>>().join(", ")
            };
            ui.label(RichText::new(text).color(p.text));
            ui.add_space(8.0);
            if !channels.is_empty() && !pending && can_edit {
                clear =
                    widgets::button(ui, Kind::Secondary, Some(icon::X), l.tr("DiscordBotAdminChannelClear")).clicked();
            }
            false
        });
        if clear {
            env.confirm(
                l.tr("DiscordBotAdminChannelClearTitle"),
                l.tr("DiscordBotAdminChannelClearText").to_owned(),
                l.tr("DiscordBotAdminChannelClear"),
                false,
                PanelEvent::ClearAdminChannel,
            );
        }

        // The audit log under its own name and picture (through a webhook).
        let saved_audit = format_id(panel.settings.lock().audit_channel_id);
        let mut audit_channel = panel.editor.audit_channel_id_text().to_owned();
        if fields::text(ui, l, f(l, "DiscordBotAuditChannel", can_edit), &mut audit_channel, &saved_audit, false)
            && can_edit
        {
            // Its reset button undoes an unsaved change; it never clears a saved ID.
            if !panel.editor.set_audit_channel_id_text(&audit_channel) {
                env.error(l.tr("DiscordBotIdLooksLikeToken"));
            }
            panel.edited();
        }
        secret_row(ui, panel, env, SecretSlot::AuditWebhook, "DiscordBotAuditWebhook");
        text_setting(ui, panel, l, "DiscordBotAuditName", |e| &mut e.audit_name, &defaults.audit_name);
        text_setting(ui, panel, l, "DiscordBotAuditAvatar", |e| &mut e.audit_avatar_url, &defaults.audit_avatar_url);

        fields::title(ui, l.tr("DiscordBotLimits"));
        let e = &mut panel.editor;
        let mut changed = false;
        changed |= limit(
            ui,
            l,
            "DiscordBotCooldown",
            can_edit,
            &mut e.cooldown_seconds,
            limits::COOLDOWN,
            defaults.cooldown_seconds,
        );
        changed |= limit(
            ui,
            l,
            "DiscordBotCriticalLimit",
            can_edit,
            &mut e.critical_limit,
            limits::CRITICAL_LIMIT,
            defaults.critical_limit,
        );
        changed |= limit(
            ui,
            l,
            "DiscordBotCriticalWindow",
            can_edit,
            &mut e.critical_window_minutes,
            limits::CRITICAL_WINDOW,
            defaults.critical_window_minutes,
        );
        changed |= limit(
            ui,
            l,
            "DiscordBotLockoutAttempts",
            can_edit,
            &mut e.lockout_attempts,
            limits::LOCKOUT_ATTEMPTS,
            defaults.lockout_attempts,
        );
        changed |= limit(
            ui,
            l,
            "DiscordBotLockoutMinutes",
            can_edit,
            &mut e.lockout_minutes,
            limits::LOCKOUT_MINUTES,
            defaults.lockout_minutes,
        );
        changed |= limit(
            ui,
            l,
            "DiscordBotMaxPause",
            can_edit,
            &mut e.max_pause_minutes,
            limits::MAX_PAUSE,
            defaults.max_pause_minutes,
        );
        changed |= limit(
            ui,
            l,
            "DiscordBotActionDelay",
            can_edit,
            &mut e.action_delay_minutes,
            limits::ACTION_DELAY,
            defaults.action_delay_minutes,
        );
        let choices_default = join_choices(&defaults.postpone_choices);
        changed |= fields::text(
            ui,
            l,
            f(l, "DiscordBotPostponeChoices", can_edit),
            &mut e.postpone_choices_text,
            &choices_default,
            false,
        );
        if changed && can_edit {
            panel.edited();
        }

        check_block(ui, panel, env);
    });
}

fn apply_super_admin(panel: &mut Panel, env: &Env) {
    let l = env.l;
    if !panel.can_edit {
        return;
    }
    let Some(id) = panel.super_admin.check(&panel.editor) else { return };
    let current = panel.editor.super_admin_user_id();
    if current == 0 {
        panel.apply(PanelEvent::SuperAdmin(id));
        return;
    }
    env.confirm(
        l.tr("DiscordBotSuperAdminConfirmTitle"),
        l.tf("DiscordBotSuperAdminConfirmText", &[&id, &current]),
        l.tr("Yes"),
        false,
        PanelEvent::SuperAdmin(id),
    );
}

/// "Check security": a traffic light list of the saved settings and, while connected, of the server on Discord.
fn check_block(ui: &mut Ui, panel: &mut Panel, env: &Env) {
    let l = env.l;
    let p = Palette::current(ui.ctx());
    let mut run = false;
    fields::custom(ui, l, f(l, "DiscordBotCheck", true).text(l.tr("DiscordBotCheckText")), true, |ui| {
        run = widgets::button_enabled(
            ui,
            Kind::Secondary,
            Some(icon::SHIELD_CHECK),
            l.tr("DiscordBotCheck"),
            !panel.checking,
        )
        .clicked();
        false
    });
    if panel.editor.is_dirty() {
        muted(ui, l.tr("DiscordBotUsesSavedSettings"));
    }
    if panel.checking {
        ui.horizontal(|ui| {
            widgets::spinner(ui, 14.0, p.text_muted);
            muted(ui, l.tr("DiscordBotChecking"));
        });
    }
    ui.add_space(4.0);
    for item in &panel.check_rows {
        let tone = rows::check_tone(item.status);
        icon_text(ui, rows::check_icon(item.status), tone.color(p), &texts::check_line(l, item), p.text);
    }
    ui.add_space(8.0);
    if !run {
        return;
    }
    panel.check_rows.clear();
    match (&panel.host, panel.sample.is_some()) {
        (Some(host), false) => {
            panel.checking = true;
            let (host, events, dialogs, ctx) = (host.clone(), env.events.clone(), env.dialogs.clone(), env.ctx.clone());
            env.rt.spawn(async move {
                let result = host.check_security(CHECK_TIMEOUT).await;
                let failed = result.as_ref().err().copied();
                let _ = events.send(PanelEvent::Checked(result.unwrap_or_default()));
                ctx.request_repaint();
                if let Some(error) = failed {
                    tracing::error!("The security check of the Discord bot failed: {error:?}");
                    dialogs.error(l.tr("Error"), host_error(l, error)).await;
                }
            });
        }
        // Without the bot (or with sample data) the saved settings and the token are checked right here.
        _ => panel.check_rows = panel.offline_check(),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// (c) Connection, community log, mod updates

fn connection_section(ui: &mut Ui, panel: &mut Panel, env: &Env) {
    let l = env.l;
    let p = Palette::current(ui.ctx());
    let can_edit = panel.can_edit;
    section(ui, icon::PLUGS_CONNECTED, Tone::Info, l.tr("DiscordBotSectionConnection"), |ui| {
        secret_row(ui, panel, env, SecretSlot::Token, "DiscordBotToken");
        if panel.token_hint {
            icon_text(ui, icon::WARNING, p.warning, l.tr("DiscordBotTokenReconnect"), p.warning);
        }
        let saved_guild = format_id(panel.settings.lock().guild_id);
        let mut guild = panel.editor.guild_id_text().to_owned();
        if fields::text(ui, l, f(l, "DiscordBotGuild", can_edit), &mut guild, &saved_guild, false) && can_edit {
            if !panel.editor.set_guild_id_text(&guild) {
                env.error(l.tr("DiscordBotIdLooksLikeToken"));
            }
            panel.edited();
        }
        let mut language = usize::from(panel.editor.language.eq_ignore_ascii_case("en"));
        let default = usize::from(DiscordBotConfig::default().language.eq_ignore_ascii_case("en"));
        if fields::combo(ui, l, f(l, "DiscordBotLanguage", can_edit), &mut language, &["Deutsch", "English"], default)
            && can_edit
        {
            panel.editor.language = if language == 1 { "en" } else { "de" }.into();
            panel.edited();
        }
    });
}

fn community_section(ui: &mut Ui, panel: &mut Panel, env: &Env) {
    let l = env.l;
    let defaults = DiscordBotConfig::default();
    let can_edit = panel.can_edit;
    section(ui, icon::MEGAPHONE, Tone::Success, l.tr("DiscordBotSectionCommunity"), |ui| {
        description(ui, l.tr("DiscordBotCommunityText"));
        let mut enabled = panel.editor.community_enabled;
        if fields::toggle(ui, l, f(l, "DiscordBotCommunityEnabled", can_edit), &mut enabled, defaults.community_enabled)
            && can_edit
        {
            panel.editor.community_enabled = enabled;
            panel.edited();
        }
        secret_row(ui, panel, env, SecretSlot::CommunityWebhook, "DiscordBotCommunityWebhook");
        text_setting(ui, panel, l, "DiscordBotCommunityName", |e| &mut e.community_name, &defaults.community_name);
        text_setting(
            ui,
            panel,
            l,
            "DiscordBotCommunityAvatar",
            |e| &mut e.community_avatar_url,
            &defaults.community_avatar_url,
        );
        let mut identity = panel.editor.bot_takes_community_identity;
        if fields::toggle(
            ui,
            l,
            f(l, "DiscordBotBotIdentity", can_edit),
            &mut identity,
            defaults.bot_takes_community_identity,
        ) && can_edit
        {
            panel.editor.bot_takes_community_identity = identity;
            panel.edited();
        }
        if limit(
            ui,
            l,
            "DiscordBotCommunityLead",
            can_edit,
            &mut panel.editor.community_lead_minutes,
            limits::COMMUNITY_LEAD,
            defaults.community_lead_minutes,
        ) && can_edit
        {
            panel.edited();
        }
    });
}

fn mod_updates_section(ui: &mut Ui, panel: &mut Panel, env: &Env) {
    let l = env.l;
    let defaults = DiscordBotConfig::default();
    let can_edit = panel.can_edit;
    section(ui, icon::PUZZLE_PIECE, Tone::Purple, l.tr("DiscordBotSectionModUpdates"), |ui| {
        description(ui, l.tr("DiscordBotModUpdatesText"));
        let mut enabled = panel.editor.mod_updates_enabled;
        if fields::toggle(
            ui,
            l,
            f(l, "DiscordBotModUpdatesEnabled", can_edit),
            &mut enabled,
            defaults.mod_updates_enabled,
        ) && can_edit
        {
            panel.editor.mod_updates_enabled = enabled;
            panel.edited();
        }
        secret_row(ui, panel, env, SecretSlot::ModUpdatesWebhook, "DiscordBotModUpdatesWebhook");
        text_setting(ui, panel, l, "DiscordBotModUpdatesName", |e| &mut e.mod_updates_name, &defaults.mod_updates_name);
        text_setting(
            ui,
            panel,
            l,
            "DiscordBotModUpdatesAvatar",
            |e| &mut e.mod_updates_avatar_url,
            &defaults.mod_updates_avatar_url,
        );
    });
}

// ---------------------------------------------------------------------------------------------------------------
// (d) Servers and commands

fn servers_section(ui: &mut Ui, panel: &mut Panel, env: &Env) {
    let l = env.l;
    let p = Palette::current(ui.ctx());
    let can_edit = panel.can_edit;
    section(ui, icon::HARD_DRIVES, Tone::Info, l.tr("DiscordBotSectionServers"), |ui| {
        description(ui, l.tr("DiscordBotServersText"));
        if env.instance_count == 0 {
            ui.add_space(6.0);
            ui.label(RichText::new(l.tr("DiscordBotServersEmpty")).italics().color(p.text_muted));
        }
        for instance in rows::instance_rows(env.instance_count) {
            let title = l.tf("DiscordBotServerInstance", &[&instance]);
            let field = Field::new(&title).text(l.tr("DiscordBotServerManaged")).enabled(can_edit);
            let mut changed = false;
            fields::custom(ui, l, field, true, |ui| {
                let mut managed = panel.editor.is_instance_managed(instance);
                if widgets::toggle(ui, &mut managed).changed() {
                    changed = rows::set_managed(&mut panel.editor, instance, managed, env.instance_count, can_edit);
                }
                false
            });
            if changed {
                panel.edited();
            }
        }
    });
}

fn commands_section(ui: &mut Ui, panel: &mut Panel, env: &Env) {
    let l = env.l;
    let p = Palette::current(ui.ctx());
    let can_edit = panel.can_edit;
    section(ui, icon::TERMINAL, Tone::Accent, l.tr("DiscordBotSectionCommands"), |ui| {
        description(ui, l.tr("DiscordBotCommandsText"));
        for group in rows::command_groups() {
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                if group.is_restricted() {
                    ui.label(RichText::new(icon::SHIELD_WARNING).color(p.warning));
                }
                ui.label(RichText::new(texts::level(l, group.level)).font(theme::semibold(14.0)).color(p.text));
            });
            ui.add_space(2.0);
            muted(ui, texts::level_description(l, group.level));
            for command in group.commands {
                let mut on = panel.editor.is_command_enabled(command);
                let field = Field::new(texts::command(l, command))
                    .text(texts::command_description(l, command))
                    .enabled(can_edit);
                let default = trebuchet_discord::command::ENABLED_BY_DEFAULT.contains(&command);
                if fields::toggle(ui, l, field, &mut on, default) && can_edit {
                    panel.editor.set_command_enabled(command, on);
                    panel.edited();
                }
            }
        }
    });
}

// ---------------------------------------------------------------------------------------------------------------
// (e) Audit log

fn audit_section(ui: &mut Ui, panel: &mut Panel, env: &Env) {
    let l = env.l;
    let p = Palette::current(ui.ctx());
    section(ui, icon::SCROLL, Tone::Neutral, l.tr("DiscordBotSectionAudit"), |ui| {
        description(ui, l.tr("DiscordBotAuditText"));
        ui.add_space(6.0);
        if widgets::button(ui, Kind::Secondary, Some(icon::FOLDER_OPEN), l.tr("DiscordBotOpenFolder")).clicked() {
            open_audit_folder(panel, env);
        }
        ui.add_space(10.0);
        let rows = panel.audit_rows(l, rows::local_offset_seconds());
        if rows.is_empty() {
            ui.label(RichText::new(l.tr("DiscordBotAuditEmpty")).italics().color(p.text_muted));
            return;
        }
        Frame::new().fill(p.well).corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical()
                .id_salt("discord-bot-audit")
                .max_height(320.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    for row in rows {
                        ui.horizontal_top(|ui| {
                            ui.label(RichText::new(&row.time).font(egui::FontId::monospace(12.0)).color(p.text_muted));
                            ui.allocate_ui_with_layout(vec2(110.0, 18.0), Layout::left_to_right(Align::Min), |ui| {
                                ui.set_min_width(110.0);
                                ui.label(
                                    RichText::new(row.result).font(theme::semibold(12.5)).color(row.tone.color(p)),
                                );
                            });
                            ui.add(egui::Label::new(RichText::new(&row.text).size(12.5).color(p.text)).wrap());
                        });
                    }
                });
        });
    });
}

fn open_audit_folder(panel: &Panel, env: &Env) {
    if panel.sample.is_some() {
        tracing::info!("sample data: no audit folder");
        return;
    }
    let folder = panel.audit.directory().to_path_buf();
    if let Err(error) = std::fs::create_dir_all(&folder).and_then(|()| trebuchet_os::files::open_folder(&folder)) {
        tracing::error!("Opening the folder of the audit log failed: {error}");
        env.error(error.to_string());
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Rows

/// A setting row with the title and description of a resource key (`…` and `…Text`).
fn f(l: Lang, key: &str, enabled: bool) -> Field<'static> {
    let text_key = format!("{key}Text");
    let description = if trebuchet_i18n::has(Lang::En, &text_key) { l.tr(&text_key) } else { "" };
    Field::new(l.tr(key)).text(description).enabled(enabled)
}

/// A `TextField` of the editor.
fn text_setting(
    ui: &mut Ui,
    panel: &mut Panel,
    l: Lang,
    key: &str,
    value: impl FnOnce(&mut super::editor::DiscordBotSettingsEditor) -> &mut String,
    default: &str,
) {
    let can_edit = panel.can_edit;
    if fields::text(ui, l, f(l, key, can_edit), value(&mut panel.editor), default, false) && can_edit {
        panel.edited();
    }
}

/// An `IntField` of a limit, in the range the bot accepts.
fn limit(ui: &mut Ui, l: Lang, key: &str, enabled: bool, value: &mut i32, range: BotLimitRange, default: i32) -> bool {
    let mut v = i64::from(*value);
    if !fields::int(ui, l, f(l, key, enabled), &mut v, i64::from(range.min), i64::from(range.max), i64::from(default)) {
        return false;
    }
    let new = v.clamp(i64::from(range.min), i64::from(range.max)) as i32;
    let changed = new != *value;
    *value = new;
    changed
}

/// The add/remove list of user or role IDs (`DiscordBotIdList`). Returns whether the editor changed.
fn id_list(
    ui: &mut Ui,
    l: Lang,
    list: &mut BotIdList,
    editor: &mut super::editor::DiscordBotSettingsEditor,
    can_edit: bool,
    key: &str,
) -> bool {
    let p = Palette::current(ui.ctx());
    let mut changed = false;
    fields::custom(ui, l, f(l, key, true), true, |ui| {
        ui.vertical(|ui| {
            let rows = list.rows(editor);
            if rows.is_empty() {
                ui.label(RichText::new(l.tr("DiscordBotListEmpty")).italics().color(p.text_muted));
            }
            for row in rows {
                ui.horizontal(|ui| {
                    if row.locked {
                        let (rect, response) = ui.allocate_exact_size(vec2(34.0, 30.0), egui::Sense::hover());
                        ui.painter().text(
                            rect.center(),
                            Align2::CENTER_CENTER,
                            icon::LOCK,
                            theme::regular(15.0),
                            p.text_muted,
                        );
                        response.on_hover_text(l.tr("DiscordBotLocked"));
                    } else {
                        let remove = ui
                            .add_enabled_ui(can_edit, |ui| widgets::icon_button(ui, icon::TRASH, l.tr("Remove")))
                            .inner;
                        if remove.clicked() {
                            changed |= list.remove(editor, row, can_edit);
                        }
                    }
                    ui.add(
                        egui::Label::new(RichText::new(row.id.to_string()).font(egui::FontId::monospace(13.0)))
                            .selectable(true),
                    );
                    if row.locked {
                        widgets::chip(ui, Tone::Accent, l.tr("DiscordBotSuperAdmin"));
                    }
                });
            }
            if can_edit {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let input = ui.add(
                        egui::TextEdit::singleline(&mut list.input)
                            .hint_text(RichText::new(l.tr("DiscordBotIdWatermark")).color(p.text_faint))
                            .desired_width(260.0)
                            .margin(Margin::symmetric(10, 7)),
                    );
                    if input.changed() {
                        list.input_changed();
                    }
                    let enter = input.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    let add = widgets::button_enabled(
                        ui,
                        Kind::Secondary,
                        Some(icon::PLUS),
                        l.tr("Add"),
                        list.can_add(can_edit),
                    );
                    if (add.clicked() || enter && list.can_add(can_edit)) && list.add(editor, can_edit) {
                        changed = true;
                    }
                });
            }
            if let Some(error) = list.error() {
                error_text(ui, texts::id_input(l, error));
            }
        });
        false
    });
    changed
}

/// A write-only secret (`SecretField`): whether it is saved, never the secret; replace and remove.
fn secret_row(ui: &mut Ui, panel: &mut Panel, env: &Env, slot: SecretSlot, key: &str) {
    let l = env.l;
    let p = Palette::current(ui.ctx());
    let mut outcome = SecretOutcome::Nothing;
    let mut remove = false;
    let field = panel.secret_mut(slot);
    fields::custom(ui, l, f(l, key, true), true, |ui| {
        ui.vertical(|ui| {
            ui.set_max_width(600.0);
            if field.is_set() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icon::CHECK_CIRCLE).color(p.success));
                    ui.label(RichText::new(field.saved_text(l)).font(theme::semibold(13.5)).color(p.text));
                    if field.can_replace() {
                        ui.add_space(8.0);
                        if widgets::button(ui, Kind::Secondary, Some(icon::SWAP), l.tr("DiscordBotReplace")).clicked() {
                            field.start_replace();
                        }
                        remove = widgets::button(ui, Kind::Danger, Some(icon::TRASH), l.tr("Remove")).clicked();
                    }
                });
            }
            if let Some(note) = field.note(l) {
                icon_text(ui, icon::INFO, p.text_muted, &note, p.text_muted);
            }
            if field.is_editing() {
                let watermark = field.watermark(l);
                ui.horizontal(|ui| {
                    let input = ui.add(
                        egui::TextEdit::singleline(&mut field.input)
                            .password(true)
                            .char_limit(200)
                            .hint_text(RichText::new(watermark).color(p.text_faint))
                            .desired_width(380.0_f32.min(ui.available_width() - 200.0).max(160.0))
                            .margin(Margin::symmetric(10, 7)),
                    );
                    let enter = input.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    let save = widgets::button_enabled(
                        ui,
                        Kind::Primary,
                        Some(icon::FLOPPY_DISK),
                        l.tr("Save"),
                        !field.input.trim().is_empty(),
                    );
                    if save.clicked() || enter {
                        outcome = field.submit();
                    }
                    if field.is_set() && widgets::button(ui, Kind::Ghost, None, l.tr("Cancel")).clicked() {
                        field.cancel_replace();
                    }
                });
            }
            if let Some(problem) = field.problem_text(l) {
                error_text(ui, &problem);
            }
        });
        false
    });
    panel.secret_done(slot, outcome);
    if remove {
        let (title, text) = match slot {
            SecretSlot::Token => ("DiscordBotTokenRemoveTitle", "DiscordBotTokenRemoveText"),
            _ => ("DiscordBotWebhookRemoveTitle", "DiscordBotWebhookRemoveText"),
        };
        env.confirm(l.tr(title), l.tr(text).to_owned(), l.tr("Remove"), true, PanelEvent::RemoveSecret(slot));
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Texts

/// A wrapping line with an icon in front.
fn icon_text(ui: &mut Ui, glyph: &str, glyph_color: egui::Color32, text: &str, color: egui::Color32) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(RichText::new(glyph).color(glyph_color));
        ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
    });
}

fn error_text(ui: &mut Ui, text: &str) {
    let p = Palette::current(ui.ctx());
    ui.add(egui::Label::new(RichText::new(text).size(12.5).color(p.danger)).wrap());
}

fn muted(ui: &mut Ui, text: &str) {
    let p = Palette::current(ui.ctx());
    ui.add(egui::Label::new(RichText::new(text).size(12.5).color(p.text_muted)).wrap());
}

/// The explanation at the top of a section.
fn description(ui: &mut Ui, text: &str) {
    ui.add_space(2.0);
    muted(ui, text);
    ui.add_space(4.0);
}

/// A highlighted note: an icon tile, an optional bold line and the text, on the soft color of its tone.
pub fn callout(ui: &mut Ui, tone: Tone, glyph: &str, title: Option<&str>, text: &str) {
    let p = Palette::current(ui.ctx());
    let color = tone.color(p);
    Frame::new()
        .fill(p.soft(color))
        .stroke(Stroke::new(1.0, crate::theme::tint(color, 0.35)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                ui.label(RichText::new(glyph).size(26.0).color(color));
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    if let Some(title) = title {
                        ui.add(egui::Label::new(RichText::new(title).font(theme::semibold(15.0)).color(p.text)).wrap());
                    }
                    ui.add(egui::Label::new(RichText::new(text).color(p.text)).wrap());
                });
            });
        });
}
