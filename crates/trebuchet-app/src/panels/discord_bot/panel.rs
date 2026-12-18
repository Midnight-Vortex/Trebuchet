//! What the panel keeps and does between frames (port of the logic of `DiscordBotPanel`): edits go to a copy
//! ([`DiscordBotSettingsEditor`]) and reach the settings only through Save, which writes nothing that is not valid. The
//! token and the webhooks are write-only ([`SecretField`]). Nothing here changes permissions through Discord, and
//! nothing here ever shows, logs or keeps the token.

use super::editor::DiscordBotSettingsEditor;
use super::host::{DiscordBotHost, secret_protector};
use super::rows::{AuditRow, BotIdList, IdListKind, StatusView, SuperAdminInput};
use super::sample;
use super::secret::{BotTokenSecretStore, BotWebhookSecretStore, SampleSecretStore, SecretField, SecretKind};
use super::settings_file::DiscordBotSettingsFile;
use crate::i18n::Lang;
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use trebuchet_core::GameEdition;
use trebuchet_discord::audit::{BotAuditEntry, BotAuditLog};
use trebuchet_discord::secrets::{BotTokenStore, BotWebhooks, process_environment};
use trebuchet_discord::security::{BotSecurityInput, build_security_checks};
use trebuchet_discord::{BotCheckItem, BotConfigIssue, BotPolicy, DiscordBotConfig, DiscordBotState, DiscordBotStatus};

/// The panel shows the newest entries of the audit log.
const AUDIT_ROWS: usize = 200;

/// Which secret field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretSlot {
    Token,
    AuditWebhook,
    CommunityWebhook,
    ModUpdatesWebhook,
}

/// What the flows (dialogs, the bot) report back to the panel.
pub enum PanelEvent {
    /// The new super admin was confirmed.
    SuperAdmin(u64),
    /// Every channel again, confirmed (applies with the next save).
    ClearAdminChannel,
    /// Removing a secret was confirmed.
    RemoveSecret(SecretSlot),
    /// The security check ended (empty after an error, which a dialog told).
    Checked(Vec<BotCheckItem>),
}

/// How a save ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveOutcome {
    Saved,
    /// Not valid: the issues are shown and kept up to date while editing.
    Refused,
    /// The file could not be written.
    Failed(String),
}

/// The sample bot (sample data only).
pub struct SampleBot {
    pub status: DiscordBotStatus,
}

pub struct Panel {
    pub settings: Arc<DiscordBotSettingsFile>,
    pub editor: DiscordBotSettingsEditor,
    /// False when the settings file could not be read: nothing can be saved or started.
    pub can_edit: bool,
    show_issues: bool,
    /// Why the last save was refused, kept up to date while editing.
    pub issues: Vec<BotConfigIssue>,
    pub users: BotIdList,
    pub roles: BotIdList,
    pub super_admin: SuperAdminInput,
    pub token: SecretField,
    pub audit_webhook: SecretField,
    pub community_webhook: SecretField,
    pub mod_updates_webhook: SecretField,
    /// A new token was saved while the bot runs: it takes it with a reconnect.
    pub token_hint: bool,
    pub audit: Arc<BotAuditLog>,
    audit_entries: Vec<BotAuditEntry>,
    audit_rows: Vec<AuditRow>,
    audit_rows_lang: Option<Lang>,
    audit_inbox: Arc<Mutex<Vec<BotAuditEntry>>>,
    audit_listener: Option<u64>,
    pub checking: bool,
    pub check_rows: Vec<BotCheckItem>,
    /// The bot of the window; `None` until the launcher is connected (and always with sample data).
    pub host: Option<Arc<DiscordBotHost>>,
    pub sample: Option<SampleBot>,
    /// The token, for the check before the launcher is connected (never loaded otherwise).
    tokens: Option<BotTokenStore>,
    pub events: (Sender<PanelEvent>, Receiver<PanelEvent>),
    pub help_open: bool,
    /// The pass the help window was drawn in (it is drawn once per pass).
    pub help_pass: Option<u64>,
    /// The pass the panel was drawn in last: a gap means it was shown again.
    pub last_pass: Option<u64>,
}

impl Panel {
    /// The settings of `edition` in `config_dir`, their secrets next to them, the audit log in `log_dir`.
    pub fn load(edition: GameEdition, config_dir: &Path, log_dir: &Path) -> Self {
        let settings = DiscordBotSettingsFile::load(&DiscordBotConfig::path_in(config_dir, edition));
        let protector = secret_protector();
        let tokens = BotTokenStore::new(&settings.token_path, protector.clone(), process_environment());
        let webhooks = BotWebhooks::for_token_path(&settings.token_path, protector);
        let webhook = |store| SecretField::new(Box::new(BotWebhookSecretStore(store)), SecretKind::Webhook);
        let token = SecretField::new(
            Box::new(BotTokenSecretStore::new(tokens.clone(), process_environment())),
            SecretKind::Token,
        );
        Self::new(
            settings,
            [token, webhook(webhooks.audit), webhook(webhooks.community), webhook(webhooks.mod_updates)],
            Arc::new(BotAuditLog::new(log_dir, AUDIT_ROWS)),
            Some(tokens),
            None,
        )
    }

    /// Sample data: nothing is read or written.
    pub fn sample() -> Self {
        let secret = |kind, set| SecretField::new(Box::new(SampleSecretStore::new(kind, set)), kind);
        let mut panel = Self::new(
            DiscordBotSettingsFile::in_memory(sample::config()),
            [
                secret(SecretKind::Token, true),
                secret(SecretKind::Webhook, true),
                secret(SecretKind::Webhook, true),
                secret(SecretKind::Webhook, false),
            ],
            // Never written to: entries come from the bot, and there is none.
            Arc::new(BotAuditLog::new(std::path::PathBuf::new(), AUDIT_ROWS)),
            None,
            Some(SampleBot { status: sample::connected_status() }),
        );
        panel.audit_entries = sample::audit_entries();
        panel
    }

    fn new(
        settings: DiscordBotSettingsFile,
        [token, audit_webhook, community_webhook, mod_updates_webhook]: [SecretField; 4],
        audit: Arc<BotAuditLog>,
        tokens: Option<BotTokenStore>,
        sample: Option<SampleBot>,
    ) -> Self {
        let mut editor = DiscordBotSettingsEditor::new();
        editor.load(&settings.lock());
        let can_edit = settings.is_loaded();
        Self {
            settings: Arc::new(settings),
            editor,
            can_edit,
            show_issues: false,
            issues: Vec::new(),
            users: BotIdList::new(IdListKind::Users),
            roles: BotIdList::new(IdListKind::Roles),
            super_admin: SuperAdminInput::default(),
            token,
            audit_webhook,
            community_webhook,
            mod_updates_webhook,
            token_hint: false,
            audit,
            audit_entries: Vec::new(),
            audit_rows: Vec::new(),
            audit_rows_lang: None,
            audit_inbox: Arc::default(),
            audit_listener: None,
            checking: false,
            check_rows: Vec::new(),
            host: None,
            sample,
            tokens,
            events: std::sync::mpsc::channel(),
            help_open: false,
            help_pass: None,
            last_pass: None,
        }
    }

    /// Listens to the audit log of the bot; written on its threads, shown in the next frame.
    pub fn listen_to_audit(&mut self, ctx: &egui::Context) {
        if self.audit_listener.is_some() || self.sample.is_some() {
            return;
        }
        let inbox = self.audit_inbox.clone();
        let ctx = ctx.clone();
        let id = self.audit.add_listener(Arc::new(move |entry: &BotAuditEntry| {
            if let Ok(mut inbox) = inbox.lock() {
                inbox.push(entry.clone());
            }
            ctx.request_repaint();
        }));
        self.audit_listener = Some(id);
        self.reload_audit();
    }

    pub fn secret_mut(&mut self, slot: SecretSlot) -> &mut SecretField {
        match slot {
            SecretSlot::Token => &mut self.token,
            SecretSlot::AuditWebhook => &mut self.audit_webhook,
            SecretSlot::CommunityWebhook => &mut self.community_webhook,
            SecretSlot::ModUpdatesWebhook => &mut self.mod_updates_webhook,
        }
    }

    /// The panel is shown again (`DisplayPanel`): the settings are read again unless there are unsaved edits, the
    /// secrets are looked at again, half typed secrets are dropped.
    pub fn display(&mut self) {
        {
            let config = self.settings.lock();
            if self.editor.is_dirty() {
                self.editor.refresh_admin_channels(&config);
            } else {
                self.editor.load(&config);
            }
        }
        for slot in
            [SecretSlot::Token, SecretSlot::AuditWebhook, SecretSlot::CommunityWebhook, SecretSlot::ModUpdatesWebhook]
        {
            let field = self.secret_mut(slot);
            field.input.clear();
            field.refresh();
        }
        self.reload_audit();
    }

    /// Something was edited (`OnEdited`): the issues of a refused save follow every edit.
    pub fn edited(&mut self) {
        if self.show_issues {
            self.issues = self.editor.validate(&self.settings.lock()).issues;
        }
    }

    /// Writes the edits when they are valid (`OnSave`). The caller applies them to the running bot.
    pub fn save(&mut self) -> SaveOutcome {
        if !self.can_edit {
            return SaveOutcome::Refused;
        }
        let result = {
            let settings = self.settings.clone();
            trebuchet_discord::service::edit_bot_config(&settings.config, |config| {
                self.editor.save(config, |c| settings.write(c))
            })
        };
        match result {
            Ok(issues) if !issues.is_empty() => {
                // Keep the list up to date with every further edit until it is saved.
                self.show_issues = true;
                self.issues = issues;
                SaveOutcome::Refused
            }
            Ok(_) => {
                self.show_issues = false;
                self.issues.clear();
                tracing::info!(
                    "Discord bot settings saved ({} users, {} roles)",
                    self.editor.user_ids().len(),
                    self.editor.role_ids().len()
                );
                SaveOutcome::Saved
            }
            Err(error) => {
                tracing::error!("Saving the Discord bot settings failed: {error}");
                SaveOutcome::Failed(error)
            }
        }
    }

    /// Drops every edit (`OnRevert`).
    pub fn revert(&mut self) {
        self.editor.load(&self.settings.lock());
        self.show_issues = false;
        self.issues.clear();
        self.users.clear_input();
        self.roles.clear_input();
        self.super_admin.cancel();
    }

    /// Applies what a flow reported.
    pub fn apply(&mut self, event: PanelEvent) {
        match event {
            PanelEvent::SuperAdmin(id) => {
                if self.can_edit && self.editor.set_super_admin(id) {
                    self.super_admin.cancel();
                    self.edited();
                }
            }
            PanelEvent::ClearAdminChannel => {
                if self.can_edit {
                    self.editor.clear_admin_channel();
                    self.edited();
                }
            }
            PanelEvent::RemoveSecret(slot) => {
                let outcome = self.secret_mut(slot).remove();
                self.secret_done(slot, outcome);
            }
            PanelEvent::Checked(items) => {
                self.checking = false;
                self.check_rows = items;
            }
        }
    }

    /// Logs what happened to a secret, and whether the bot needs a reconnect for a new token.
    pub fn secret_done(&mut self, slot: SecretSlot, outcome: super::secret::SecretOutcome) {
        use super::secret::SecretOutcome as O;
        let what = if slot == SecretSlot::Token { "token" } else { "webhook" };
        match outcome {
            O::Nothing => {}
            O::Saved => {
                tracing::info!("Discord bot {what} saved");
                if slot == SecretSlot::Token {
                    let state = self.status_of_bot().map(|s| s.state);
                    self.token_hint = matches!(
                        state,
                        Some(DiscordBotState::Connected | DiscordBotState::Starting | DiscordBotState::Error)
                    );
                }
            }
            O::Removed => {
                tracing::info!("Discord bot {what} removed");
                if slot == SecretSlot::Token {
                    self.token_hint = false;
                }
            }
            O::Failed(error) => tracing::error!("Storing the Discord bot {what} failed: {error}"),
        }
    }

    /// The bot as it is now; `None` when there is none (yet).
    pub fn status_of_bot(&self) -> Option<DiscordBotStatus> {
        if let Some(sample) = &self.sample {
            return Some(sample.status.clone());
        }
        let host = self.host.as_ref()?;
        if host.is_shut_down() {
            return None;
        }
        host.service().map(|s| s.status())
    }

    /// What the status card shows (`RefreshStatus`). The bot may have set the admin channel from Discord meanwhile.
    pub fn refresh_status(&mut self) -> StatusView {
        self.editor.refresh_admin_channels(&self.settings.lock());
        let status = self.status_of_bot();
        let available = self.sample.is_some() || self.host.as_ref().is_some_and(|h| h.is_available());
        StatusView::new(status.as_ref(), available)
    }

    /// The check without the bot (before the launcher is connected): the saved settings and the token; everything
    /// Discord would have to tell is yellow, as with a bot that is not connected.
    pub fn offline_check(&self) -> Vec<BotCheckItem> {
        let config = self.settings.lock();
        if self.sample.is_some() {
            return sample::checks(&config);
        }
        let stored = self.tokens.as_ref().is_some_and(BotTokenStore::has_token);
        let readable = self.tokens.as_ref().is_some_and(|t| t.load().is_some());
        build_security_checks(&BotSecurityInput {
            token_stored: stored,
            token_readable: readable,
            issues: BotPolicy::create(Some(&config)).issues,
            guild_id: config.guild_id,
            role_ids: config.allowed_role_ids.clone(),
            admin_channel_id: config.allowed_channel_ids.first().copied().unwrap_or(0),
            connected: false,
            live: None,
        })
    }

    /// The audit log from scratch (`ReloadAudit`): the newest first.
    fn reload_audit(&mut self) {
        if self.sample.is_some() {
            return;
        }
        if let Ok(mut inbox) = self.audit_inbox.lock() {
            inbox.clear();
        }
        self.audit_entries = self.audit.recent();
        self.audit_entries.reverse();
        self.audit_rows_lang = None;
    }

    /// The rows of the audit log in the language of the window, with the entries written since the last frame.
    pub fn audit_rows(&mut self, l: Lang, offset_seconds: i64) -> &[AuditRow] {
        let incoming: Vec<BotAuditEntry> =
            self.audit_inbox.lock().map(|mut i| std::mem::take(&mut *i)).unwrap_or_default();
        for entry in incoming {
            // Written right while the log was read again: it is there already.
            if self.audit_entries.iter().take(16).any(|e| *e == entry) {
                continue;
            }
            self.audit_entries.insert(0, entry);
            self.audit_entries.truncate(AUDIT_ROWS);
            self.audit_rows_lang = None;
        }
        if self.audit_rows_lang != Some(l) {
            self.audit_rows = self.audit_entries.iter().map(|e| AuditRow::new(l, e, offset_seconds)).collect();
            self.audit_rows_lang = Some(l);
        }
        &self.audit_rows
    }

    /// Sample data: start and stop change what is shown.
    pub fn sample_state(&mut self, connected: bool) {
        if let Some(sample) = &mut self.sample {
            sample.status = if connected { sample::connected_status() } else { sample::stopped_status() };
        }
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        if let Some(id) = self.audit_listener.take() {
            self.audit.remove_listener(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panels::discord_bot::editor::tests::{ADMIN, USER, valid_config};
    use crate::panels::discord_bot::host::tests::{host_of, runtime};
    use trebuchet_discord::audit::BotAuditResult;
    use trebuchet_discord::{BotCheckKind, BotCheckStatus, BotConfigIssueKind};

    fn panel(root: &Path, valid: bool) -> Panel {
        let path = DiscordBotConfig::path_in(root, GameEdition::Enhanced);
        if valid {
            valid_config(&path).save().unwrap();
        }
        Panel::load(GameEdition::Enhanced, root, &root.join("logs"))
    }

    #[test]
    fn a_refused_save_shows_its_issues_until_it_is_saved() {
        let root = tempfile::tempdir().unwrap();
        let mut panel = panel(root.path(), false);
        assert!(panel.can_edit && !panel.editor.is_dirty());
        assert_eq!(panel.save(), SaveOutcome::Refused);
        assert!(panel.issues.iter().any(|i| i.kind == BotConfigIssueKind::GuildMissing));
        panel.editor.set_guild_id_text("100000000000000001");
        panel.edited();
        assert!(!panel.issues.iter().any(|i| i.kind == BotConfigIssueKind::GuildMissing), "Kept up to date");
        panel.editor.set_super_admin(ADMIN);
        panel.roles.input = "300000000000000001".into();
        assert!(panel.roles.add(&mut panel.editor, true));
        panel.edited();
        assert!(panel.issues.is_empty());
        assert_eq!(panel.save(), SaveOutcome::Saved);
        let file = DiscordBotConfig::path_in(root.path(), GameEdition::Enhanced);
        assert_eq!(DiscordBotConfig::load_strict(&file).unwrap().super_admin_user_id, ADMIN, "Written to its file");
        panel.editor.set_guild_id_text("abc");
        panel.edited();
        assert!(panel.issues.is_empty(), "Edits after a save are checked by the next save");
        panel.revert();
        assert!(!panel.editor.is_dirty() && panel.editor.guild_id_text() == "100000000000000001");
    }

    #[test]
    fn unreadable_settings_can_not_be_edited() {
        let root = tempfile::tempdir().unwrap();
        let path = DiscordBotConfig::path_in(root.path(), GameEdition::Enhanced);
        std::fs::write(&path, "{ \"GuildId\": [1] }").unwrap();
        let mut panel = Panel::load(GameEdition::Enhanced, root.path(), &root.path().join("logs"));
        assert!(!panel.can_edit && panel.settings.load_error.is_some());
        panel.editor.auto_start = true;
        assert_eq!(panel.save(), SaveOutcome::Refused);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ \"GuildId\": [1] }", "Never written");
        panel.apply(PanelEvent::SuperAdmin(USER));
        assert_eq!(panel.editor.super_admin_user_id(), 0, "Nothing is changed");
    }

    #[test]
    fn confirmed_flows_reach_the_editor() {
        let root = tempfile::tempdir().unwrap();
        let mut panel = panel(root.path(), true);
        panel.super_admin.begin(true);
        panel.apply(PanelEvent::SuperAdmin(USER));
        assert!(panel.editor.super_admin_user_id() == USER && !panel.super_admin.editing && panel.editor.is_dirty());
        {
            let mut config = panel.settings.lock();
            config.set_admin_channel(400_000_000_000_000_001).unwrap();
        }
        let status = panel.refresh_status();
        assert_eq!(panel.editor.admin_channel_ids(), [400_000_000_000_000_001], "The channel the bot set is shown");
        assert!(status.state == DiscordBotState::Stopped && !status.can_start, "No launcher: nothing to start");
        panel.apply(PanelEvent::ClearAdminChannel);
        assert!(panel.editor.clear_admin_channel_pending());
        panel.checking = true;
        panel.apply(PanelEvent::Checked(vec![BotCheckItem::new(BotCheckKind::Token, BotCheckStatus::Ok, "")]));
        assert!(!panel.checking && panel.check_rows.len() == 1);
    }

    #[test]
    fn the_check_works_before_the_launcher_is_connected() {
        let root = tempfile::tempdir().unwrap();
        let panel = panel(root.path(), true);
        let items = panel.offline_check();
        let status = |kind| items.iter().find(|i| i.kind == kind).map(|i| i.status);
        assert_eq!(status(BotCheckKind::Settings), Some(BotCheckStatus::Ok));
        assert_eq!(status(BotCheckKind::Connection), Some(BotCheckStatus::Warning), "Not connected");
        // The token may come from the environment of the machine that runs the test; the settings decide the rest.
        assert!(status(BotCheckKind::Token).is_some());
    }

    #[test]
    fn the_status_and_the_audit_log_of_a_running_bot() {
        let root = tempfile::tempdir().unwrap();
        let rt = runtime();
        let mut panel = panel(root.path(), true);
        let (host, bot) = host_of(DiscordBotSettingsFile::load(&panel.settings.path), &rt, false);
        panel.host = Some(host.clone());
        let status = panel.refresh_status();
        assert!(status.can_start && !status.can_stop, "A bot that is there can be started");
        rt.block_on(host.start()).unwrap();
        let status = panel.refresh_status();
        assert!(status.is_connected() && status.can_stop && status.can_reconnect);
        panel.token.input = crate::panels::discord_bot::editor::tests::sample_token();
        let outcome = panel.token.submit();
        panel.secret_done(SecretSlot::Token, outcome);
        // Without DPAPI the token can not be stored: then there is nothing to reconnect for.
        assert_eq!(panel.token_hint, panel.token.is_set() && !panel.token.is_from_environment());
        host.shutdown(std::time::Duration::from_secs(1));
        assert!(panel.status_of_bot().is_none() && FakeBotCount::disposals(&bot) == 1);

        let ctx = egui::Context::default();
        panel.listen_to_audit(&ctx);
        let entry = BotAuditEntry {
            time: trebuchet_discord::util::from_unix(1_790_000_000),
            result: BotAuditResult::Denied,
            user_id: USER,
            user_name: "Eve".into(),
            guild_id: 1,
            channel_id: 2,
            command: None,
            parameters: String::new(),
            detail: "MissingRole".into(),
        };
        panel.audit.write(entry);
        let rows = panel.audit_rows(Lang::En, 0);
        assert!(rows.len() == 1 && rows[0].text.contains("Eve") && rows[0].text.contains("MissingRole"));
        panel.display();
        assert_eq!(panel.audit_rows(Lang::De, 0).len(), 1, "Shown once after the log was read again");
    }

    struct FakeBotCount;

    impl FakeBotCount {
        fn disposals(bot: &crate::panels::discord_bot::host::tests::FakeBot) -> u32 {
            bot.disposals.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    #[test]
    fn sample_data_is_complete_and_never_written() {
        let mut panel = Panel::sample();
        assert!(panel.can_edit && panel.token.is_set() && !panel.mod_updates_webhook.is_set());
        assert!(panel.refresh_status().is_connected() && panel.audit_rows(Lang::De, 0).len() == 5);
        panel.editor.cooldown_seconds = 5;
        assert_eq!(panel.save(), SaveOutcome::Saved);
        assert!(panel.settings.path.as_os_str().is_empty() && !panel.settings.is_persistent());
        panel.sample_state(false);
        assert!(panel.refresh_status().can_start);
        assert!(panel.offline_check().iter().all(|c| c.status == BotCheckStatus::Ok));
    }
}
