//! Game saves (`ClientProfilePanel`): the file menu of the client profiles and their settings, in the groups and
//! with the defaults of the original. Bound to sample values until `trebuchet-data::ClientProfile` is connected.

use crate::app::AppState;
use crate::fields::{self, Field, section};
use crate::i18n::{Lang, LangExt};
use crate::theme::{self, Palette};
use crate::widgets::{self, Kind, Tone, icon_button};
use egui::{Align, Layout, RichText, Ui};
use egui_phosphor::regular as icon;

/// The values the panel edits (the fields of `ClientProfile`).
#[derive(Debug, Clone, PartialEq)]
pub struct ClientProfileView {
    pub enable_console_on_hotkey: bool,
    pub console_hotkey: usize,
    pub background_sound: bool,
    pub remove_intro_video: bool,
    pub use_all_cores: bool,
    pub mount_mods_in_place: bool,
    pub process_priority: usize,
    pub cpu_thread_affinity: u64,
    pub ultra_anisotropy: bool,
    pub added_texture_pool: i64,
    pub enable_async_scene: bool,
    pub configured_internet_speed: i64,
    pub log: bool,
    pub tot_admin_do_not_load_server_list: bool,
    pub log_filters: String,
}

impl Default for ClientProfileView {
    /// The defaults of `ClientProfile`.
    fn default() -> Self {
        Self {
            enable_console_on_hotkey: false,
            console_hotkey: 0,
            background_sound: false,
            remove_intro_video: false,
            use_all_cores: false,
            mount_mods_in_place: false,
            process_priority: 0,
            cpu_thread_affinity: 0xffff_ffff_ffff,
            ultra_anisotropy: false,
            added_texture_pool: 0,
            enable_async_scene: false,
            configured_internet_speed: 50_000,
            log: false,
            tot_admin_do_not_load_server_list: false,
            log_filters: String::new(),
        }
    }
}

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

pub fn show(ui: &mut Ui, s: &mut AppState) {
    let l = s.lang;
    let p = Palette::current(ui.ctx());
    file_menu(ui, l, &s.demo.saves.clone(), &mut s.client.save);
    ui.add_space(14.0);

    let v = &mut s.client_profile;
    let d = ClientProfileView::default();
    let mut changed = false;
    let enhanced = s.edition.is_enhanced();
    let experiments = s.store.ui.experiments;

    section(ui, icon::SLIDERS_HORIZONTAL, Tone::Accent, l.tr("CatGeneral"), |ui| {
        changed |= fields::toggle(
            ui,
            l,
            f(l, "SettingEnableConsoleOnHotkey"),
            &mut v.enable_console_on_hotkey,
            d.enable_console_on_hotkey,
        );
        changed |=
            fields::combo(ui, l, f(l, "SettingConsoleHotkey"), &mut v.console_hotkey, &CONSOLE_KEYS, d.console_hotkey);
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
        changed |=
            fields::combo(ui, l, f(l, "SettingProcessPrio"), &mut v.process_priority, &priorities, d.process_priority);
        let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(8);
        changed |= fields::cpu_affinity(
            ui,
            l,
            f(l, "SettingCpuAffinity"),
            &mut v.cpu_thread_affinity,
            cpus,
            d.cpu_thread_affinity,
        );
    });
    section(ui, icon::MONITOR, Tone::Success, l.tr("CatGraphics"), |ui| {
        changed |= fields::toggle(ui, l, f(l, "SettingUltraAniso"), &mut v.ultra_anisotropy, d.ultra_anisotropy);
        changed |= fields::int_slider(
            ui,
            l,
            f(l, "SettingTexPool"),
            &mut v.added_texture_pool,
            0,
            4000,
            100,
            d.added_texture_pool,
        );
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
            changed |= fields::int_slider(
                ui,
                l,
                f(l, "SettingInternetSpeed").experiment(true),
                &mut v.configured_internet_speed,
                10_000,
                100_000,
                1000,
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
        changed |= fields::multiline(ui, l, f(l, "SettingLogFilter"), &mut v.log_filters, &d.log_filters);
    });
    if changed {
        // The original saves the profile on every change (WhenFieldChanged(SaveProfile)).
        tracing::debug!("client profile changed");
    }
    ui.label(
        RichText::new(format!(
            "{}  {}",
            icon::FLOPPY_DISK,
            l.t("Größe des Speicherstands: 1,8 GB", "Size of the save: 1.8 GB")
        ))
        .font(theme::regular(12.0))
        .color(p.text_faint),
    );
}

/// A field with the title and description of a resource key (`Setting…` and `Setting…Text`).
fn f(l: Lang, key: &'static str) -> Field<'static> {
    let text_key = format!("{key}Text");
    let description = if trebuchet_i18n::has(trebuchet_i18n::Lang::En, &text_key) { l.tr(&text_key) } else { "" };
    Field::new(l.tr(key)).text(description)
}

/// The file menu of a profile kind (`FileMenuViewModel`): choose, create, import, export, duplicate, rename,
/// delete, open the folder.
pub fn file_menu(ui: &mut Ui, l: Lang, items: &[&str], selected: &mut usize) {
    ui.horizontal(|ui| {
        super::dashboard::combo(ui, "file-menu", items, selected, 240.0, true);
        icon_button(ui, icon::PLUS, l.t("Neu", "New"));
        icon_button(ui, icon::COPY, l.t("Duplizieren", "Duplicate"));
        icon_button(ui, icon::NOTE_PENCIL, l.t("Umbenennen", "Rename"));
        icon_button(ui, icon::FILE_ARROW_DOWN, l.t("Importieren", "Import"));
        icon_button(ui, icon::FILE_ARROW_UP, l.t("Exportieren", "Export"));
        icon_button(ui, icon::FOLDER_OPEN, l.t("Ordner öffnen", "Open folder"));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            widgets::button(ui, Kind::Danger, Some(icon::TRASH), l.t("Löschen", "Delete"));
        });
    });
}
