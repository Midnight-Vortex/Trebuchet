//! Server saves (`ServerProfilePanel`): the file menu of the server saves and every setting of the selected one, in
//! the groups, order and with the defaults and conditions of the original (saved shortly after editing), plus the
//! notification texts all servers share (in the settings of the edition).

use crate::app::AppState;
use crate::fields::{self, Field, section};
use crate::i18n::{Lang, LangExt};
use crate::profile_menu;
use crate::store::File;
use crate::theme::{self, Palette};
use crate::widgets::{self, Kind, Tone};
use egui::{RichText, Ui};
use egui_phosphor::regular as icon;
use std::time::Duration;
use trebuchet_data::localized::{self, UiLanguage};
use trebuchet_data::server_profile::RestartWarning;
use trebuchet_data::{Sequence, ServerProfile, TimeSpan};

/// Text being edited, for the save it belongs to.
#[derive(Default)]
pub struct ServerSavesView {
    save: Option<String>,
    sudo_admins: String,
    log_filters: String,
    /// The webhook field as typed (the save keeps it trimmed).
    webhooks: String,
    /// The sequence being edited: `true` the starting one, `false` the stopping one.
    pub sequence: Option<bool>,
    /// The network field and the RCon test.
    pub network: super::server_network::NetworkView,
}

/// The file menu of the saves: it stays above the page while the page scrolls (`panels::pinned`).
pub fn pinned(ui: &mut Ui, s: &mut AppState) {
    s.server_saves.rescan();
    if let Some(action) = profile_menu::show(ui, s.lang, &s.server_saves) {
        // Written first; a failed write is shown and never locks the menu.
        s.server_saves.flush();
        profile_menu::act(s, &s.server_saves, action);
    }
}

pub fn show(ui: &mut Ui, s: &mut AppState) {
    body(ui, s);
    s.server_saves.poll_save(ui.ctx(), std::time::Instant::now());
}

fn body(ui: &mut Ui, s: &mut AppState) {
    let l = s.lang;
    let p = Palette::current(ui.ctx());
    s.server_saves.rescan();
    if s.server_saves.busy() {
        ui.disable();
    }
    if let Some(error) = &s.server_saves.error {
        widgets::status_card(ui, Tone::Danger.color(p), |ui| {
            let action = if s.server_saves.profile.is_some() { "save" } else { "load" };
            ui.label(RichText::new(format!("Failed to {action} the profile ({error})")).color(p.text));
        });
        return;
    }
    let language = UiLanguage::from_culture(l.code());
    let selected = s.server_saves.selected.clone();
    if s.server_view.save != selected {
        s.server_view.save = selected;
        s.server_view.sequence = None;
        s.server_view.network.save_changed();
        // New profiles start with the English library defaults: show them in the UI language.
        if let Some(profile) = s.server_saves.profile.as_mut()
            && (localized::localize_profile(profile, language)
                | trebuchet_data::log_filters::ensure_required_server_filters(&mut profile.log_filters))
        {
            s.server_saves.save();
        }
        let profile = s.server_saves.profile.as_ref();
        s.server_view.sudo_admins = profile.map(|x| x.sudo_super_admins.join("\n")).unwrap_or_default();
        s.server_view.log_filters = profile.map(|x| x.log_filters.join("\n")).unwrap_or_default();
        s.server_view.webhooks = profile.map(|x| x.discord_web_hook_notifications.clone()).unwrap_or_default();
    }
    if let Some(starting) = s.server_view.sequence {
        super::sequence_editor::show(ui, s, starting);
        return;
    }
    let enhanced = s.edition.is_enhanced();
    let maps = s.maps.clone();
    s.server_view.network.sample = s.sample;
    let view = &mut s.server_view;
    let Some(v) = s.server_saves.profile.as_mut() else { return };
    let d = ServerProfile::default();
    let mut changed = false;
    let mut open_sequence = None;
    let mut network = None;

    let page = ui;
    let mut sections = fields::Sections::begin(page, "server-save");
    let ui = &mut sections.ui;
    section(ui, icon::GAME_CONTROLLER, Tone::Accent, l.tr("CatServerSettings"), |ui| {
        changed |= fields::text(ui, l, f(l, "SettingServerName"), &mut v.server_name, &d.server_name, false);
        changed |= fields::text(ui, l, f(l, "SettingServerPass"), &mut v.server_password, "", true);
        changed |= fields::text(ui, l, f(l, "SettingServerAdminPass"), &mut v.admin_password, "", true);
        changed |= int(ui, l, f(l, "SettingServerMaxPlayer"), &mut v.max_players, (0, i32::MAX), d.max_players);
        let regions = [
            l.tr("SettingServerRegionEurope"),
            l.tr("SettingServerRegionNorthAmerica"),
            l.tr("SettingServerRegionAsia"),
            l.tr("SettingServerRegionAustralia"),
            l.tr("SettingServerRegionSouthAmerica"),
            l.tr("SettingServerRegionJapan"),
        ];
        changed |= combo(ui, l, f(l, "SettingServerRegion"), &mut v.server_region, &regions, d.server_region);
        let presets: Vec<(&str, &str)> = maps.iter().map(|m| (m.name.as_str(), m.path.as_str())).collect();
        changed |= fields::map(ui, l, f(l, "SettingServerMap"), &mut v.map, &presets, &d.map);
        let voice = [l.tr("VoiceChatUnchanged"), l.tr("VoiceChatDisabled"), l.tr("VoiceChatEnabled")];
        changed |= combo(ui, l, f(l, "SettingServerVoiceChat"), &mut v.voice_chat_mode, &voice, d.voice_chat_mode);
        changed |= fields::text(
            ui,
            l,
            f(l, "SettingServerAdditionalArgs"),
            &mut v.additional_arguments,
            &d.additional_arguments,
            false,
        );
        if fields::multiline(ui, l, f(l, "SettingSudoAdminList"), &mut view.sudo_admins, "") {
            v.sudo_super_admins = lines(&view.sudo_admins);
            changed = true;
        }
        changed |= fields::toggle(
            ui,
            l,
            f(l, "SettingTotAdminPrecision"),
            &mut v.disable_high_precision_move_tool,
            d.disable_high_precision_move_tool,
        );
    });

    section(ui, icon::ARROWS_CLOCKWISE, Tone::Warning, l.tr("CatRestartSettings"), |ui| {
        for (starting, key, sequence) in [
            (true, "SettingServerStartingSequence", &v.starting_sequence),
            (false, "SettingServerStoppingSequence", &v.stopping_sequence),
        ] {
            if sequence_row(ui, l, key, sequence) {
                open_sequence = Some(starting);
            }
        }
        changed |= fields::toggle(ui, l, f(l, "SettingServerKillZombies"), &mut v.kill_zombies, d.kill_zombies);
        changed |= int(
            ui,
            l,
            f(l, "SettingServerZombieDuration"),
            &mut v.zombie_check_seconds,
            (30, i32::MAX),
            d.zombie_check_seconds,
        );
        changed |=
            fields::toggle(ui, l, f(l, "SettingServerCrashRestart"), &mut v.restart_when_down, d.restart_when_down);
        changed |= fields::toggle(
            ui,
            l,
            f(l, "SettingServerRequiresRestartFile"),
            &mut v.requires_restart_file_check,
            d.requires_restart_file_check,
        );
        changed |= fields::toggle(ui, l, f(l, "SettingServerAutoRestart"), &mut v.auto_restart, d.auto_restart);
        if v.auto_restart {
            let mut times: Vec<Duration> = v.auto_restart_daily_time.iter().map(|t| duration(*t)).collect();
            let default: Vec<Duration> = d.auto_restart_daily_time.iter().map(|t| duration(*t)).collect();
            if fields::time_list(ui, l, f(l, "SettingServerAutoRestartDailyTime"), &mut times, &default) {
                v.auto_restart_daily_time = times.into_iter().map(TimeSpan::from_duration).collect();
                changed = true;
            }
            changed |= int(
                ui,
                l,
                f(l, "SettingServerAutoRestartMaxPerDay"),
                &mut v.auto_restart_max_per_day,
                (0, i32::MAX),
                d.auto_restart_max_per_day,
            );
            changed |= time_span(
                ui,
                l,
                f(l, "SettingServerAutoRestartMinUptime"),
                &mut v.auto_restart_min_uptime,
                d.auto_restart_min_uptime,
                Duration::from_secs(10 * 60),
            );
        }
    });

    section(ui, icon::MEGAPHONE, Tone::Info, l.tr("CatRestartWarnings"), |ui| {
        changed |= fields::toggle(
            ui,
            l,
            f(l, "SettingServerUseRestartWarnings"),
            &mut v.use_restart_warnings,
            d.use_restart_warnings,
        );
        if v.use_restart_warnings {
            let mut warnings: Vec<(Duration, String)> =
                v.restart_warnings.iter().map(|w| (duration(w.before), w.message.clone())).collect();
            let default: Vec<(Duration, String)> =
                localized::restart_warnings(language).into_iter().map(|w| (duration(w.before), w.message)).collect();
            if fields::restart_warnings(ui, l, f(l, "SettingServerRestartWarnings"), &mut warnings, &default) {
                v.restart_warnings = warnings
                    .into_iter()
                    .map(|(before, message)| RestartWarning { before: TimeSpan::from_duration(before), message })
                    .collect();
                changed = true;
            }
            changed |= fields::toggle(
                ui,
                l,
                f(l, "SettingServerRestartEarlyWhenEmpty"),
                &mut v.restart_early_when_empty,
                d.restart_early_when_empty,
            );
            changed |= fields::text(
                ui,
                l,
                f(l, "SettingServerMessageRestarted"),
                &mut v.message_restarted,
                localized::restarted_message(language),
                false,
            );
        }
        changed |=
            fields::text(ui, l, f(l, "SettingServerMessageReady"), &mut v.message_ready, &d.message_ready, false);
        changed |= fields::text(
            ui,
            l,
            f(l, "SettingServerMessageShutdown"),
            &mut v.message_shutdown,
            &d.message_shutdown,
            false,
        );
    });

    section(ui, icon::ARCHIVE, Tone::Success, l.tr("CatBackupAutomation"), |ui| {
        changed |= fields::toggle(
            ui,
            l,
            f(l, "SettingServerBackupOnShutdown"),
            &mut v.backup_on_shutdown,
            d.backup_on_shutdown,
        );
        if v.backup_on_shutdown {
            changed |= fields::directory(
                ui,
                l,
                f(l, "SettingServerBackupDirectory"),
                &mut v.backup_directory,
                &d.backup_directory,
            );
            changed |= fields::toggle(
                ui,
                l,
                f(l, "SettingServerBackupLimit"),
                &mut v.backup_limit_enabled,
                d.backup_limit_enabled,
            );
            if v.backup_limit_enabled {
                changed |= int(
                    ui,
                    l,
                    f(l, "SettingServerBackupLimitDays"),
                    &mut v.backup_limit_days,
                    (1, 3650),
                    d.backup_limit_days,
                );
            }
        }
        let modes = [
            l.tr("ScriptModeNone"),
            l.tr("ScriptModeBeforeStart"),
            l.tr("ScriptModeShutdownBeforeBackup"),
            l.tr("ScriptModeShutdownAfterBackup"),
        ];
        changed |= combo(ui, l, f(l, "SettingServerScriptMode"), &mut v.script_mode, &modes, d.script_mode);
        if v.script_mode != ServerProfile::SCRIPT_MODE_NONE {
            changed |= fields::file(
                ui,
                l,
                f(l, "SettingServerScriptPath"),
                &mut v.script_path,
                &d.script_path,
                ("Script", &["bat", "cmd", "ps1", "exe"]),
            );
            changed |= fields::text(
                ui,
                l,
                f(l, "SettingServerScriptArguments"),
                &mut v.script_arguments,
                &d.script_arguments,
                false,
            );
        }
    });
    // The update scripts belong to the settings of the edition (all servers).
    let mut config_changed = false;
    {
        let config = &mut s.store.config;
        section(ui, icon::TERMINAL_WINDOW, Tone::Neutral, l.t("Skripte bei Updates", "Scripts on updates"), |ui| {
            config_changed |=
                fields::text(ui, l, f(l, "SettingScriptBeforeUpdate"), &mut config.script_before_update, "", false);
            config_changed |=
                fields::text(ui, l, f(l, "SettingScriptAfterUpdate"), &mut config.script_after_update, "", false);
        });
    }

    section(ui, icon::CPU, Tone::Info, l.tr("CatPerformance"), |ui| {
        changed |= int(
            ui,
            l,
            f(l, "SettingServerMaximumTickRate"),
            &mut v.maximum_tick_rate,
            (1, i32::MAX),
            d.maximum_tick_rate,
        );
        changed |= fields::toggle(ui, l, f(l, "SettingServerUseAllCores"), &mut v.use_all_cores, d.use_all_cores);
        let priorities = [
            l.tr("SettingProcessPrioNormal"),
            l.tr("SettingProcessPrioAboveNormal"),
            l.tr("SettingProcessPrioHigh"),
            l.tr("SettingProcessPrioRealtime"),
            l.tr("SettingProcessPrioUnchanged"),
        ];
        changed |= combo(
            ui,
            l,
            f(l, "SettingServerProcessPriority"),
            &mut v.process_priority,
            &priorities,
            d.process_priority,
        );
        changed |= fields::toggle(
            ui,
            l,
            f(l, "SettingServerEnforceProcessSettings"),
            &mut v.enforce_process_settings,
            d.enforce_process_settings,
        );
        let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(8);
        let mut mask = v.cpu_thread_affinity as u64;
        if fields::cpu_affinity(
            ui,
            l,
            f(l, "SettingServerCPUThreadAffinity"),
            &mut mask,
            cpus,
            ServerProfile::CPU_THREAD_AFFINITY_DEFAULT as u64,
        ) {
            v.cpu_thread_affinity = mask as i64;
            changed = true;
        }
    });

    section(ui, icon::PLUGS, Tone::Purple, l.tr("CatPorts"), |ui| {
        changed |= int(
            ui,
            l,
            f(l, "SettingServerGameClientPort"),
            &mut v.game_client_port,
            (i32::MIN, i32::MAX),
            d.game_client_port,
        );
        // The raw UDP port is the game port + 1: shown, not editable.
        let mut raw = i64::from(v.game_client_port) + 1;
        fields::int(
            ui,
            l,
            f(l, "SettingServerRawUDPPort").enabled(false),
            &mut raw,
            i64::MIN,
            i64::MAX,
            i64::from(d.game_client_port) + 1,
        );
        changed |= int(
            ui,
            l,
            f(l, "SettingServerSourceQueryPort"),
            &mut v.source_query_port,
            (i32::MIN, i32::MAX),
            d.source_query_port,
        );
        changed |=
            fields::toggle(ui, l, f(l, "SettingServerEnableMultiHome"), &mut v.enable_multi_home, d.enable_multi_home);
        if v.enable_multi_home {
            changed |= fields::text(
                ui,
                l,
                f(l, "SettingServerMultiHomeAddress"),
                &mut v.multi_home_address,
                &d.multi_home_address,
                false,
            );
            changed |= fields::toggle(
                ui,
                l,
                f(l, "SettingServerEnableMultiHomeHttp"),
                &mut v.enable_multi_home_http,
                d.enable_multi_home_http,
            );
        }
        let (multi_home, action) = super::server_network::field(ui, l, &mut view.network, v);
        changed |= multi_home;
        network = action;
    });

    section(ui, icon::TERMINAL, Tone::Accent, l.tr("CatRCon"), |ui| {
        changed |= fields::toggle(ui, l, f(l, "SettingServerEnableRCon"), &mut v.enable_rcon, d.enable_rcon);
        if v.enable_rcon {
            changed |= int(ui, l, f(l, "SettingServerRConPort"), &mut v.rcon_port, (0, 65535), d.rcon_port);
            changed |= fields::text(ui, l, f(l, "SettingServerRConPassword"), &mut v.rcon_password, "", true);
            changed |=
                int(ui, l, f(l, "SettingServerRConMaxKarma"), &mut v.rcon_max_karma, (0, i32::MAX), d.rcon_max_karma);
            let methods = ["broadcast", "server (Pippi)", "totpop"];
            changed |= combo(
                ui,
                l,
                f(l, "SettingServerRConBroadcastMethod"),
                &mut v.rcon_broadcast_method,
                &methods,
                d.rcon_broadcast_method,
            );
            if super::server_network::rcon_test(ui, l, &view.network) {
                network = Some(super::server_network::NetworkAction::RconTest);
            }
        }
    });

    section(ui, icon::SHIELD_CHECK, Tone::Success, l.tr("CatAntiCheat"), |ui| {
        changed |= fields::toggle(ui, l, f(l, "SettingServerEnableVAC"), &mut v.enable_vac, d.enable_vac);
        changed |=
            fields::toggle(ui, l, f(l, "SettingServerEnableBattleEye"), &mut v.enable_battle_eye, d.enable_battle_eye);
    });

    section(ui, icon::DISCORD_LOGO, Tone::Purple, l.tr("CatDiscord"), |ui| {
        if fields::multiline(ui, l, f(l, "SettingServerDiscordNotificationsWebhook"), &mut view.webhooks, "") {
            v.discord_web_hook_notifications = view.webhooks.trim().to_string();
            changed = true;
        }
        changed |= fields::text(
            ui,
            l,
            f(l, "SettingServerDiscordBotName"),
            &mut v.discord_bot_name,
            &d.discord_bot_name,
            false,
        );
        changed |=
            fields::toggle(ui, l, f(l, "SettingServerDiscordTimestamp"), &mut v.discord_timestamp, d.discord_timestamp);
        changed |= fields::toggle(
            ui,
            l,
            f(l, "SettingServerNotifyIpChange"),
            &mut v.notify_external_ip_change,
            d.notify_external_ip_change,
        );
    });

    section(ui, icon::DOTS_THREE, Tone::Neutral, l.tr("CatMiscellaneous"), |ui| {
        changed |= fields::toggle(ui, l, f(l, "SettingServerLog"), &mut v.log, d.log);
        changed |= fields::toggle(ui, l, f(l, "SettingServerNoAISpawn"), &mut v.no_ai_spawn, d.no_ai_spawn);
        changed |= int(
            ui,
            l,
            f(l, "SettingServerThrallDistance"),
            &mut v.thrall_max_relevant_distance,
            (0, ServerProfile::THRALL_MAX_RELEVANT_DISTANCE_MAXIMUM),
            d.thrall_max_relevant_distance,
        );
        // A setting of the Enhanced mod system (dw.*): Legacy has no extracted copies to skip.
        if enhanced {
            let field = Field::new(l.tr("SettingMountModsInPlace")).text(l.tr("SettingServerMountModsInPlaceText"));
            changed |= fields::toggle(ui, l, field, &mut v.mount_mods_in_place, d.mount_mods_in_place);
        }
        let default_filters = ServerProfile::log_filters_default().join("\n");
        if fields::multiline(ui, l, f(l, "SettingServerLogFilters"), &mut view.log_filters, &default_filters) {
            v.log_filters = lines(&view.log_filters);
            changed = true;
        }
    });

    if changed {
        s.server_saves.save();
    }
    if let Some(action) = network {
        super::server_network::run(s, action);
    }

    // Notification templates are shared by all servers (moved here from the application settings).
    {
        let config = &mut s.store.config;
        section(ui, icon::BELL, Tone::Warning, l.tr("CatNotificationAllServers"), |ui| {
            for (text, library_default, value) in localized::config_templates(config) {
                let title_key = text.key.replacen("Default", "Setting", 1);
                let title =
                    if trebuchet_i18n::has(trebuchet_i18n::Lang::En, &title_key) { l.tr(&title_key) } else { text.key };
                let default = localized_default(text, library_default, language);
                config_changed |= fields::text(ui, l, Field::new(title), value, default, false);
            }
        });
    }
    sections.end(page);
    let ui = page;
    if config_changed {
        s.store.changed(File::Config);
    }
    if let Some(starting) = open_sequence {
        s.server_view.sequence = Some(starting);
    }
    if let Some(bytes) = s.server_saves.size() {
        ui.label(
            RichText::new(format!(
                "{}  {}  {}",
                icon::FLOPPY_DISK,
                l.t("Größe des Speicherstands:", "Size of the save:"),
                l.size(bytes)
            ))
            .font(theme::regular(12.0))
            .color(p.text_faint),
        );
    }
}

/// `LocalizedDefaults.Get`: the text in the UI language, the library default when the language lacks it.
fn localized_default(
    text: &'static trebuchet_data::texts::Text,
    library_default: &'static str,
    language: UiLanguage,
) -> &'static str {
    let value = text.get(language);
    if value.is_empty() { library_default } else { value }
}

/// `SequenceEditorField`: the number of actions and a button that opens the editor.
fn sequence_row(ui: &mut Ui, l: Lang, key: &'static str, sequence: &Sequence) -> bool {
    let description = l.tf(&format!("{key}Text"), &[&sequence.actions.len()]);
    let mut open = false;
    fields::custom(ui, l, Field::new(l.tr(key)).text(&description), true, |ui| {
        open = widgets::button(ui, Kind::Secondary, Some(icon::LIST_CHECKS), l.tr("Edit")).clicked();
        false
    });
    open
}

/// An `IntField` of an `i32` value.
fn int(ui: &mut Ui, l: Lang, f: Field<'_>, value: &mut i32, (min, max): (i32, i32), default: i32) -> bool {
    let mut v = i64::from(*value);
    if !fields::int(ui, l, f, &mut v, i64::from(min), i64::from(max), i64::from(default)) {
        return false;
    }
    *value = v.clamp(i64::from(min), i64::from(max)) as i32;
    true
}

/// A `ComboBoxField` of an `i32` index.
fn combo(ui: &mut Ui, l: Lang, f: Field<'_>, value: &mut i32, options: &[&str], default: i32) -> bool {
    let mut index = (*value).clamp(0, options.len() as i32 - 1) as usize;
    if !fields::combo(ui, l, f, &mut index, options, default.max(0) as usize) {
        return false;
    }
    *value = index as i32;
    true
}

/// A `DurationField` of a `TimeSpan` with a minimum.
fn time_span(ui: &mut Ui, l: Lang, f: Field<'_>, value: &mut TimeSpan, default: TimeSpan, min: Duration) -> bool {
    let mut d = duration(*value);
    if !fields::duration(ui, l, f, &mut d, duration(default)) {
        return false;
    }
    let new = TimeSpan::from_duration(d.max(min));
    let changed = new != *value;
    *value = new;
    changed
}

fn duration(span: TimeSpan) -> Duration {
    span.to_duration().unwrap_or_default()
}

/// The lines of a multi-line field, without empty ones (`Split(NewLine, RemoveEmptyEntries)` after `Trim`).
fn lines(text: &str) -> Vec<String> {
    text.trim().lines().map(|x| x.trim_end_matches('\r')).filter(|x| !x.is_empty()).map(String::from).collect()
}

/// A field with the title and description of a resource key (`Setting…` and `Setting…Text`).
fn f(l: Lang, key: &'static str) -> Field<'static> {
    let text_key = format!("{key}Text");
    let description = if trebuchet_i18n::has(trebuchet_i18n::Lang::En, &text_key) { l.tr(&text_key) } else { "" };
    Field::new(l.tr(key)).text(description)
}
