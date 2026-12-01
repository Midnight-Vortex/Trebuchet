//! The "Network configuration" field of a server save (`NetworkInfoField`) and its RCon test button
//! (`ServerProfilePanel.SendRConTestMessage`): local adapters with IP and MAC (one can become the MultiHome address),
//! the external IP, a local test of the ports of the save and the connection info to share with players.

use crate::app::{AppEvent, AppState};
use crate::fields::{self, Field};
use crate::i18n::{Lang, LangExt};
use crate::theme::{self, Palette};
use crate::widgets::{self, Kind, Tone};
use egui::{RichText, Ui};
use egui_phosphor::regular as icon;
use std::time::Duration;
use trebuchet_data::ServerProfile;
use trebuchet_data::files::store::ProfileStore;
use trebuchet_net::{ExternalIpProvider, NetworkAdapterInfo, PortProtocol, ServerPortKind, ServerPortTest};

/// What the field keeps between frames.
#[derive(Default)]
pub struct NetworkView {
    /// Sample data: made-up adapters instead of the ones of this PC (screenshots).
    pub sample: bool,
    /// Read when the field shows the first time and with "Refresh".
    adapters: Option<Vec<NetworkAdapterInfo>>,
    selected: usize,
    busy: bool,
    /// The last result (translation key).
    status: Option<(Tone, &'static str)>,
    ports: Vec<ServerPortTest>,
    rcon_busy: bool,
    /// The answer of the last RCon test, one line per instance.
    rcon: Option<String>,
}

/// What a background job of the field found.
pub enum NetworkEvent {
    /// The external IP was asked again (empty: no answer).
    ExternalIp(String),
    /// The port test ended.
    Ports(Vec<ServerPortTest>),
    /// The connection info is on the clipboard.
    Copied,
    /// The RCon test ended.
    Rcon(String),
}

/// A button of the field.
pub enum NetworkAction {
    Refresh,
    TestPorts,
    CopyConnection,
    RconTest,
}

impl NetworkView {
    /// Another save is shown: its results are gone (the adapters stay).
    pub fn save_changed(&mut self) {
        self.status = None;
        self.ports.clear();
        self.rcon = None;
    }

    pub fn apply(&mut self, event: NetworkEvent) {
        match event {
            NetworkEvent::ExternalIp(ip) => {
                self.busy = false;
                self.status = ip.is_empty().then_some((Tone::Danger, "NetworkExternalIpFailed"));
            }
            NetworkEvent::Ports(ports) => {
                self.busy = false;
                self.status = Some(if ports.iter().all(|x| x.result.available) {
                    (Tone::Success, "NetworkPortsFree")
                } else {
                    (Tone::Warning, "NetworkPortsInUse")
                });
                self.ports = ports;
            }
            NetworkEvent::Copied => self.status = Some((Tone::Success, "ConnectionInfoCopied")),
            NetworkEvent::Rcon(text) => {
                self.rcon_busy = false;
                self.rcon = Some(text);
            }
        }
    }

    /// `LoadAdapters`: the adapter of the MultiHome address is selected, else the first.
    fn load_adapters(&mut self, multi_home: &str) {
        let adapters = if self.sample { sample_adapters() } else { trebuchet_net::local_adapters() };
        self.selected = adapters.iter().position(|x| x.address == multi_home.trim()).unwrap_or(0);
        self.adapters = Some(adapters);
    }
}

fn sample_adapters() -> Vec<NetworkAdapterInfo> {
    let adapter = |name: &str, address: &str, mac: &str| NetworkAdapterInfo {
        name: name.into(),
        address: address.into(),
        mac_address: mac.into(),
    };
    vec![
        adapter("Ethernet", "192.168.178.20", "3C-7C-3F-A1-52-0E"),
        adapter("Wi-Fi", "192.168.178.41", "8C-17-59-D2-04-B7"),
    ]
}

/// The field (shown in the ports section). Returns `(changed, action)`: "Use for MULTIHOME" changes the save.
pub fn field(ui: &mut Ui, l: Lang, view: &mut NetworkView, v: &mut ServerProfile) -> (bool, Option<NetworkAction>) {
    if view.adapters.is_none() {
        view.load_adapters(&v.multi_home_address);
    }
    let p = Palette::current(ui.ctx());
    let mut changed = false;
    let mut action = None;
    let f = Field::new(l.tr("SettingServerNetworkTools")).text(l.tr("SettingServerNetworkToolsText"));
    fields::custom(ui, l, f, true, |ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            let adapters = view.adapters.as_deref().unwrap_or_default();
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(l.tr("NetworkAdapter")).color(p.text_muted));
                let shown = adapters.get(view.selected).map_or_else(|| "–".to_string(), ToString::to_string);
                egui::ComboBox::from_id_salt("network_adapter").width(300.0).selected_text(shown).show_ui(ui, |ui| {
                    for (index, adapter) in adapters.iter().enumerate() {
                        ui.selectable_value(&mut view.selected, index, adapter.to_string());
                    }
                });
                let adapter = adapters.get(view.selected);
                if widgets::button_enabled(
                    ui,
                    Kind::Secondary,
                    Some(icon::NETWORK),
                    l.tr("NetworkUseAsMultiHome"),
                    adapter.is_some(),
                )
                .on_hover_text(l.tr("NetworkUseAsMultiHomeTip"))
                .clicked()
                    && let Some(adapter) = adapter
                {
                    // `UseAsMultiHome`: the address of the adapter, MultiHome on.
                    v.multi_home_address = adapter.address.clone();
                    v.enable_multi_home = true;
                    changed = true;
                }
            });
            if let Some(mac) = adapters.get(view.selected).map(|x| x.mac_address.as_str()).filter(|x| !x.is_empty()) {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(l.tr("NetworkMacAddress")).color(p.text_muted));
                    ui.label(RichText::new(mac).font(egui::FontId::monospace(12.5)).color(p.text));
                    if widgets::icon_button(ui, icon::COPY, l.t("Kopieren", "Copy")).clicked() {
                        ui.ctx().copy_text(mac.to_string());
                    }
                });
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new(l.tr("NetworkExternalIp")).color(p.text_muted));
                let ip = ExternalIpProvider::shared().cached();
                let ip = if ip.is_empty() { "–".to_string() } else { ip };
                ui.label(RichText::new(ip).font(egui::FontId::monospace(12.5)).color(p.text));
            });
            ui.horizontal_wrapped(|ui| {
                let idle = !view.busy;
                if widgets::button_enabled(
                    ui,
                    Kind::Secondary,
                    Some(icon::ARROWS_CLOCKWISE),
                    l.tr("NetworkRefresh"),
                    idle,
                )
                .clicked()
                {
                    action = Some(NetworkAction::Refresh);
                }
                if widgets::button_enabled(ui, Kind::Secondary, Some(icon::PLUGS), l.tr("NetworkTestPorts"), idle)
                    .clicked()
                {
                    action = Some(NetworkAction::TestPorts);
                }
                if widgets::button(ui, Kind::Secondary, Some(icon::CLIPBOARD_TEXT), l.tr("CopyConnectionInfo"))
                    .on_hover_text(l.tr("CopyConnectionInfoTip"))
                    .clicked()
                {
                    action = Some(NetworkAction::CopyConnection);
                }
                if view.busy {
                    widgets::spinner(ui, 16.0, Palette::current(ui.ctx()).text_muted);
                }
            });
            for test in &view.ports {
                port_row(ui, l, test);
            }
            if let Some((tone, key)) = view.status {
                widgets::pill(ui, tone, l.tr(key), false);
            }
        });
        false
    });
    (changed, action)
}

/// One tested port: name, number and protocol, free or the socket error.
fn port_row(ui: &mut Ui, l: Lang, test: &ServerPortTest) {
    let p = Palette::current(ui.ctx());
    let name = match test.kind {
        ServerPortKind::GameClient => "SettingServerGameClientPort",
        ServerPortKind::RawUdp => "SettingServerRawUDPPort",
        ServerPortKind::SourceQuery => "SettingServerSourceQueryPort",
        ServerPortKind::RCon => "SettingServerRConPort",
    };
    let protocol = match test.result.protocol {
        PortProtocol::Udp => "UDP",
        PortProtocol::Tcp => "TCP",
    };
    ui.horizontal(|ui| {
        ui.add_sized(
            [200.0, 18.0],
            egui::Label::new(RichText::new(l.tr(name)).font(theme::regular(12.5)).color(p.text)).truncate(),
        );
        ui.label(
            RichText::new(format!("{} / {protocol}", test.result.port))
                .font(egui::FontId::monospace(12.0))
                .color(p.text_muted),
        );
        if test.result.available {
            widgets::pill(ui, Tone::Success, l.tr("NetworkPortFree"), false);
        } else {
            widgets::pill(ui, Tone::Danger, &test.result.message, false);
        }
    });
}

/// The RCon test row (`ActionButtonField` "Send test message"): the answers of the servers of this save below.
pub fn rcon_test(ui: &mut Ui, l: Lang, view: &NetworkView) -> bool {
    let p = Palette::current(ui.ctx());
    let mut clicked = false;
    let f = Field::new(l.tr("SettingServerRConTest")).text(l.tr("SettingServerRConTestText"));
    fields::custom(ui, l, f, true, |ui| {
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                clicked = widgets::button_enabled(
                    ui,
                    Kind::Secondary,
                    Some(icon::PAPER_PLANE_TILT),
                    l.tr("RConTestSend"),
                    !view.rcon_busy,
                )
                .clicked();
                if view.rcon_busy {
                    widgets::spinner(ui, 16.0, Palette::current(ui.ctx()).text_muted);
                }
            });
            if let Some(text) = &view.rcon {
                ui.label(RichText::new(text).font(theme::regular(12.5)).color(p.text));
            }
        });
        false
    });
    clicked
}

/// Runs a button of the field for the selected save.
pub fn run(s: &mut AppState, action: NetworkAction) {
    let l = s.lang;
    let Some(profile) = s.server_saves.profile.clone() else { return };
    let view = &mut s.server_view.network;
    match action {
        NetworkAction::Refresh => {
            view.load_adapters(&profile.multi_home_address);
            view.busy = true;
            s.spawn(|_, events| async move {
                let ip = ExternalIpProvider::shared().get(true).await;
                let _ = events.send(AppEvent::Network(NetworkEvent::ExternalIp(ip)));
            });
        }
        NetworkAction::TestPorts => {
            view.busy = true;
            let bind = profile.enable_multi_home.then(|| profile.multi_home_address.clone());
            s.spawn(|_, events| async move {
                let ports = tokio::task::spawn_blocking(move || {
                    trebuchet_net::test_server_ports(
                        profile.game_client_port,
                        profile.source_query_port,
                        profile.rcon_port,
                        profile.enable_rcon,
                        bind.as_deref(),
                    )
                })
                .await
                .unwrap_or_default();
                let _ = events.send(AppEvent::Network(NetworkEvent::Ports(ports)));
            });
        }
        NetworkAction::CopyConnection => copy_connection(s, profile),
        NetworkAction::RconTest => {
            let (Some(handle), Some(name)) = (s.handle(), s.server_saves.selected.clone()) else {
                s.server_view.network.rcon = Some(l.tr("RConTestNoServer").to_string());
                return;
            };
            s.server_view.network.rcon_busy = true;
            let message = l.tr("RConTestMessage").to_string();
            s.spawn(move |_, events| async move {
                let results =
                    tokio::time::timeout(Duration::from_secs(10), handle.send_rcon_test_message(name, message)).await;
                let text = match results {
                    Ok(Ok(results)) => rcon_text(l, &results),
                    Ok(Err(e)) => e.to_string(),
                    Err(_) => l.t("Keine Antwort nach 10 Sekunden.", "No answer after 10 seconds.").to_string(),
                };
                let _ = events.send(AppEvent::Network(NetworkEvent::Rcon(text)));
            });
        }
    }
}

/// The answers of the RCon test, one line per server (`SendRConTestMessage`).
fn rcon_text(l: Lang, results: &[trebuchet_net::RconTestResult]) -> String {
    if results.is_empty() {
        return l.tr("RConTestNoServer").to_string();
    }
    let lines: Vec<String> = results
        .iter()
        .map(|r| {
            if !r.rcon_connected {
                l.tf("RConTestNoRCon", &[&r.instance])
            } else if let Some(error) = &r.error {
                l.tf("RConTestFailed", &[&r.instance, &r.command, &error])
            } else {
                let answer = if r.response.trim().is_empty() {
                    l.tr("RConTestEmptyAnswer").to_string()
                } else {
                    r.response.trim().to_string()
                };
                l.tf("RConTestSent", &[&r.instance, &r.command, &answer])
            }
        })
        .collect();
    lines.join("\n")
}

/// `OnCopyConnection`: through the launcher (the instance that uses the save, else the save with the values of
/// instance 0); without one (sample data) from the save alone.
fn copy_connection(s: &AppState, profile: ServerProfile) {
    let Some(handle) = s.handle() else {
        let edition = s.edition;
        let revision = s.steam.as_ref().map_or(0, |x| x.instance_build_id(0));
        s.spawn(move |_, events| async move {
            let provider = ExternalIpProvider::shared();
            let ip = if provider.cached().is_empty() { provider.get(false).await } else { provider.cached() };
            let context = trebuchet_data::macros::MacroContext {
                profile: Some(&profile),
                external_ip: ip,
                engine_version: if edition == trebuchet_core::GameEdition::Legacy { "UE4" } else { "UE5" }.into(),
                branch_name: edition.display_name().to_string(),
                server_revision: revision.to_string(),
                ..Default::default()
            };
            super::dashboard::copy_text(&trebuchet_data::macros::connection_info(&context));
            let _ = events.send(AppEvent::Network(NetworkEvent::Copied));
        });
        return;
    };
    let selected = s.server_saves.selected.clone();
    let store: ProfileStore<ServerProfile> = ProfileStore::for_paths(&s.store.paths());
    let instance = (0..s.instance_count()).find(|&i| {
        let uri = s.store.config.instance_profile(i);
        selected.is_some() && store.resolve_reference(uri).ok() == selected
    });
    let l = s.lang;
    s.spawn(move |dialogs, events| async move {
        let save = if instance.is_some() { None } else { Some(profile) };
        match handle.connection_info(instance.map_or(0, |i| i as i32), save).await {
            Ok(text) => {
                super::dashboard::copy_text(&text);
                let _ = events.send(AppEvent::Network(NetworkEvent::Copied));
            }
            Err(e) => dialogs.error(l.tr("CopyConnectionInfo"), e.to_string()).await,
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use trebuchet_net::{PortTestResult, RconError, RconTestResult};

    fn port(kind: ServerPortKind, available: bool) -> ServerPortTest {
        let result = PortTestResult {
            port: 7777,
            protocol: PortProtocol::Udp,
            available,
            message: if available { "Free".into() } else { "AddressAlreadyInUse: x".into() },
        };
        ServerPortTest { kind, result }
    }

    #[test]
    fn port_test_status() {
        let mut view = NetworkView { busy: true, ..Default::default() };
        view.apply(NetworkEvent::Ports(vec![port(ServerPortKind::GameClient, true)]));
        assert!(!view.busy);
        assert_eq!(view.status, Some((Tone::Success, "NetworkPortsFree")));
        view.apply(NetworkEvent::Ports(vec![
            port(ServerPortKind::GameClient, true),
            port(ServerPortKind::RCon, false),
        ]));
        assert_eq!(view.status, Some((Tone::Warning, "NetworkPortsInUse")));
        view.apply(NetworkEvent::ExternalIp(String::new()));
        assert_eq!(view.status, Some((Tone::Danger, "NetworkExternalIpFailed")));
        view.apply(NetworkEvent::ExternalIp("1.2.3.4".into()));
        assert_eq!(view.status, None);
        view.save_changed();
        assert!(view.ports.is_empty() && view.rcon.is_none());
    }

    #[test]
    fn rcon_answers() {
        let l = Lang::En;
        assert_eq!(rcon_text(l, &[]), l.tr("RConTestNoServer"));
        let result = |instance, connected, error: Option<RconError>, response: &str| RconTestResult {
            instance,
            command: "broadcast Hi".into(),
            response: response.into(),
            error,
            rcon_connected: connected,
        };
        let text = rcon_text(
            l,
            &[
                result(0, true, None, "  "),
                result(1, false, None, ""),
                result(2, true, Some(RconError::DataTooLong), ""),
                result(3, true, None, " ok "),
            ],
        );
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "Instance 0: sent \"broadcast Hi\", answer: (no answer)");
        assert!(lines[1].starts_with("Instance 1: the server runs without RCon"));
        assert_eq!(lines[2], "Instance 2: \"broadcast Hi\" failed: Data must be less than 4086 characters.");
        assert_eq!(lines[3], "Instance 3: sent \"broadcast Hi\", answer: ok");
    }
}
