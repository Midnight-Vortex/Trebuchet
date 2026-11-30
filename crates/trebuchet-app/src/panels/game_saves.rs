//! Game saves (`ClientProfilePanel`): the file menu of the client saves, the settings of the selected one in the
//! groups and with the defaults of the original (saved after every change), its server connections and its size.

use crate::app::AppState;
use crate::fields::{self, Field, section};
use crate::i18n::{Lang, LangExt};
use crate::profile_menu;
use crate::theme::{self, Palette};
use crate::widgets::{self, Kind, Tone};
use egui::{RichText, Ui};
use egui_phosphor::regular as icon;
use trebuchet_data::ClientProfile;
use trebuchet_data::client_profile::CLIENT_LOG_FILTERS_DEFAULT;

/// `ConsoleHotkeySettings.SupportedKeys`.
pub const CONSOLE_KEYS: [&str; 20] = [
    "Insert",
    "Home",
    "End",
    "PageUp",
    "PageDown",
    "Pause",
    "ScrollLock",
    "Tilde",
    "F1",
    "F2",
    "F3",
    "F4",
    "F5",
    "F6",
    "F7",
    "F8",
    "F9",
    "F10",
    "F11",
    "F12",
];

/// Text being edited in the panel, for the save it belongs to.
#[derive(Default)]
pub struct GameSavesView {
    save: Option<String>,
    log_filters: String,
}

pub fn show(ui: &mut Ui, s: &mut AppState) {
    let l = s.lang;
    let p = Palette::current(ui.ctx());
    s.client_saves.rescan();
    if let Some(action) = profile_menu::show(ui, l, &s.client_saves) {
        profile_menu::act(s, &s.client_saves, action);
    }
    ui.add_space(14.0);
    if let Some(error) = &s.client_saves.error {
        widgets::status_card(ui, Tone::Danger.color(p), |ui| {
            ui.label(RichText::new(format!("Failed to load the profile ({error})")).color(p.text));
        });
        return;
    }
    let enhanced = s.edition.is_enhanced();
    let experiments = s.store.ui.experiments;
    let selected = s.client_saves.selected.clone();
    if s.game_saves.save != selected {
        s.game_saves.save = selected.clone();
        s.game_saves.log_filters =
            s.client_saves.profile.as_ref().map(|x| x.log_filters.join("\n")).unwrap_or_default();
    }
    let Some(v) = s.client_saves.profile.as_mut() else { return };
    let d = ClientProfile::default();
    let mut changed = false;

    section(ui, icon::SLIDERS_HORIZONTAL, Tone::Accent, l.tr("CatGeneral"), |ui| {
        changed |= fields::toggle(
            ui,
            l,
            f(l, "SettingEnableConsoleOnHotkey"),
            &mut v.enable_console_on_hotkey,
            d.enable_console_on_hotkey,
        );
        let mut key = CONSOLE_KEYS.iter().position(|k| k.eq_ignore_ascii_case(&v.console_hotkey)).unwrap_or(0);
        let default_key = CONSOLE_KEYS.iter().position(|k| *k == ClientProfile::CONSOLE_HOTKEY_DEFAULT).unwrap_or(0);
        if fields::combo(ui, l, f(l, "SettingConsoleHotkey"), &mut key, &CONSOLE_KEYS, default_key) {
            v.console_hotkey = CONSOLE_KEYS[key].to_string();
            changed = true;
        }
        changed |= fields::toggle(ui, l, f(l, "SettingBackgroundSound"), &mut v.background_sound, d.background_sound);
        changed |= fields::toggle(ui, l, f(l, "SettingIntroVid"), &mut v.remove_intro_video, d.remove_intro_video);
    });
    section(ui, icon::CPU, Tone::Info, l.tr("CatProcessPerformance"), |ui| {
        changed |= fields::toggle(ui, l, f(l, "SettingUseAllCore"), &mut v.use_all_cores, d.use_all_cores);
        // A setting of the Enhanced mod system (dw.*): Legacy has no extracted copies to skip.
        if enhanced {
            changed |= fields::toggle(
                ui,
                l,
                f(l, "SettingMountModsInPlace"),
                &mut v.mount_mods_in_place,
                d.mount_mods_in_place,
            );
        }
        let priorities = [
            l.tr("SettingProcessPrioNormal"),
            l.tr("SettingProcessPrioAboveNormal"),
            l.tr("SettingProcessPrioHigh"),
            l.tr("SettingProcessPrioRealtime"),
        ];
        let mut priority = v.process_priority.clamp(0, 3) as usize;
        if fields::combo(
            ui,
            l,
            f(l, "SettingProcessPrio"),
            &mut priority,
            &priorities,
            ClientProfile::PROCESS_PRIORITY_DEFAULT as usize,
        ) {
            v.process_priority = priority as i32;
            changed = true;
        }
        let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(8);
        let mut mask = v.cpu_thread_affinity as u64;
        if fields::cpu_affinity(
            ui,
            l,
            f(l, "SettingCpuAffinity"),
            &mut mask,
            cpus,
            ClientProfile::CPU_THREAD_AFFINITY_DEFAULT as u64,
        ) {
            v.cpu_thread_affinity = mask as i64;
            changed = true;
        }
    });
    section(ui, icon::MONITOR, Tone::Success, l.tr("CatGraphics"), |ui| {
        changed |= fields::toggle(ui, l, f(l, "SettingUltraAniso"), &mut v.ultra_anisotropy, d.ultra_anisotropy);
        changed |= int(ui, l, f(l, "SettingTexPool"), &mut v.added_texture_pool, (0, 4000, 100), d.added_texture_pool);
    });
    section(ui, icon::DOTS_THREE, Tone::Neutral, l.tr("CatMiscellaneous"), |ui| {
        if experiments {
            changed |= fields::toggle(
                ui,
                l,
                f(l, "SettingAsyncScene").experiment(true),
                &mut v.enable_async_scene,
                d.enable_async_scene,
            );
            changed |= int(
                ui,
                l,
                f(l, "SettingInternetSpeed").experiment(true),
                &mut v.configured_internet_speed,
                (10_000, 100_000, 1000),
                d.configured_internet_speed,
            );
        }
        changed |= fields::toggle(ui, l, f(l, "SettingLog"), &mut v.log, d.log);
        changed |= fields::toggle(
            ui,
            l,
            f(l, "SettingAdminServerList"),
            &mut v.tot_admin_do_not_load_server_list,
            d.tot_admin_do_not_load_server_list,
        );
        let default_filters = CLIENT_LOG_FILTERS_DEFAULT.join("\n");
        if fields::multiline(ui, l, f(l, "SettingLogFilter"), &mut s.game_saves.log_filters, &default_filters) {
            v.log_filters = s
                .game_saves
                .log_filters
                .trim()
                .lines()
                .map(str::trim_end)
                .filter(|x| !x.is_empty())
                .map(String::from)
                .collect();
            changed = true;
        }
    });
    section(ui, icon::PLUGS_CONNECTED, Tone::Purple, l.t("Server-Verbindungen", "Server connections"), |ui| {
        changed |= connections(ui, l, &mut v.client_connections);
    });
    if changed {
        // The original saves the profile on every change (WhenFieldChanged(SaveProfile)).
        s.client_saves.save();
    }
    if let Some(bytes) = s.client_saves.size() {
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

/// An `IntSliderField` of an `i32` value: `(min, max, step)`.
fn int(ui: &mut Ui, l: Lang, f: Field<'_>, value: &mut i32, (min, max, step): (i64, i64, i64), default: i32) -> bool {
    let mut v = i64::from(*value);
    if !fields::int_slider(ui, l, f, &mut v, min, max, step, i64::from(default)) {
        return false;
    }
    *value = v.clamp(min, max) as i32;
    true
}

/// The server connections of the save (`ClientConnectionListView`): name, address, port and password; every edit
/// is saved, rows can be added and removed.
fn connections(ui: &mut Ui, l: Lang, list: &mut Vec<trebuchet_data::ClientConnection>) -> bool {
    let p = Palette::current(ui.ctx());
    let mut changed = false;
    let mut remove = None;
    ui.add_space(8.0);
    if list.is_empty() {
        ui.label(
            RichText::new(l.t(
                "Keine Verbindungen: Sie erscheinen im Dashboard zum direkten Verbinden beim Spielstart.",
                "No connections: they show on the dashboard to connect directly when the game starts.",
            ))
            .font(theme::regular(12.5))
            .color(p.text_muted),
        );
    }
    egui::Grid::new("client-connections").num_columns(5).spacing([10.0, 8.0]).show(ui, |ui| {
        if !list.is_empty() {
            for title in [l.t("Name", "Name"), l.t("Adresse", "Address"), "Port", l.t("Passwort", "Password")] {
                ui.label(RichText::new(title).font(theme::semibold(12.0)).color(p.text_muted));
            }
            ui.end_row();
        }
        for (i, c) in list.iter_mut().enumerate() {
            changed |= ui.add(egui::TextEdit::singleline(&mut c.name).desired_width(180.0)).changed();
            changed |= ui.add(egui::TextEdit::singleline(&mut c.ip_address).desired_width(160.0)).changed();
            changed |= ui.add(egui::DragValue::new(&mut c.port).range(0..=65535)).changed();
            changed |=
                ui.add(egui::TextEdit::singleline(&mut c.password).password(true).desired_width(140.0)).changed();
            if widgets::icon_button(ui, icon::TRASH, l.tr("Delete")).clicked() {
                remove = Some(i);
            }
            ui.end_row();
        }
    });
    if let Some(i) = remove {
        list.remove(i);
        changed = true;
    }
    ui.add_space(8.0);
    if widgets::button(ui, Kind::Secondary, Some(icon::PLUS), l.t("Verbindung hinzufügen", "Add connection")).clicked()
    {
        list.push(trebuchet_data::ClientConnection::default());
        changed = true;
    }
    ui.add_space(6.0);
    changed
}

/// A field with the title and description of a resource key (`Setting…` and `Setting…Text`).
fn f(l: Lang, key: &'static str) -> Field<'static> {
    let text_key = format!("{key}Text");
    let description = if trebuchet_i18n::has(trebuchet_i18n::Lang::En, &text_key) { l.tr(&text_key) } else { "" };
    Field::new(l.tr(key)).text(description)
}
