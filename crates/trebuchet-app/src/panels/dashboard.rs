//! Dashboard: totals, the game client and one card per server instance (`DashboardPanel`, `ServerInstanceDashboard`,
//! `ClientInstanceDashboard` of the original).

use crate::app::{AppEvent, AppState};
use crate::demo::{self, Server, ServerState};
use crate::dialogs::DelayRequest;
use crate::i18n::{Lang, LangExt};
use crate::theme::{self, Palette};
use crate::widgets::{
    self, Kind, Tone, button, button_enabled, caps, field, icon_button, pill, stat_tile, status_card,
};
use egui::{Align, CornerRadius, Frame, Layout, Margin, RichText, Stroke, Ui, vec2};
use egui_phosphor::regular as icon;

pub fn show(ui: &mut Ui, s: &mut AppState) {
    let l = s.lang;
    let servers = &s.demo.servers;
    let online = servers.iter().filter(|x| x.state == ServerState::Online).count();
    let players: u32 = servers.iter().map(|x| x.players).sum();
    let slots: u32 = servers.iter().map(|x| x.max_players).sum();
    let updates = s.demo.count(|m| matches!(m.status, demo::ModStatus::Update));
    let missing = s.demo.count(|m| matches!(m.status, demo::ModStatus::Missing | demo::ModStatus::Corrupted));

    let cols = if ui.available_width() > 1000.0 { 4 } else { 2 };
    let tiles: [(&str, Tone, &str, String, String); 4] = [
        (
            icon::HARD_DRIVES,
            Tone::Success,
            l.t("Server online", "Servers online"),
            format!("{online} / {}", servers.len()),
            l.t("1 startet · 1 abgestürzt", "1 starting · 1 crashed").to_owned(),
        ),
        (
            icon::USERS,
            Tone::Info,
            l.t("Spieler", "Players"),
            format!("{players} / {slots}"),
            l.t("Höchststand heute: 41", "Peak today: 41").to_owned(),
        ),
        (
            icon::PUZZLE_PIECE,
            Tone::Warning,
            "Mods",
            s.demo.mods.len().to_string(),
            match l {
                Lang::De => format!("{updates} Updates · {missing} Probleme"),
                Lang::En | Lang::Fr => format!("{updates} updates · {missing} problems"),
            },
        ),
        (
            icon::CLOCK_COUNTDOWN,
            Tone::Accent,
            l.t("Nächster Neustart", "Next restart"),
            "14:15".into(),
            l.t("Instanz 0 · Mod-Update", "Instance 0 · mod update").to_owned(),
        ),
    ];
    ui.spacing_mut().item_spacing = vec2(16.0, 16.0);
    for row in tiles.chunks(cols) {
        ui.columns(cols, |columns| {
            for (col, (glyph, tone, label, value, sub)) in columns.iter_mut().zip(row) {
                stat_tile(col, glyph, *tone, label, value, sub);
            }
        });
    }

    ui.add_space(12.0);
    widgets::section_header(
        ui,
        l.t("Spiel", "Game"),
        Some(l.t("Conan Exiles auf diesem PC", "Conan Exiles on this PC")),
        |_| {},
    );
    client_card(ui, s);

    ui.add_space(12.0);
    let count = s.demo.servers.len();
    let subtitle = match l {
        Lang::De => format!("{count} Instanzen · Daten in %ProgramData%\\totchinuko\\trebuchet"),
        Lang::En | Lang::Fr => format!("{count} instances · data in %ProgramData%\\totchinuko\\trebuchet"),
    };
    widgets::section_header(ui, l.t("Server-Instanzen", "Server instances"), Some(&subtitle), |ui| {
        icon_button(ui, icon::CHECK_CIRCLE, l.t("Prüfe Daten", "Verify files"));
        icon_button(ui, icon::PUZZLE_PIECE, l.t("Aktualisiere Mods", "Update mods"));
        icon_button(ui, icon::CLOUD_ARROW_DOWN, l.t("Aktualisiere Server", "Update servers"));
        ui.add_space(6.0);
        button(ui, Kind::Danger, Some(icon::SKULL), l.t("Alles beenden", "Kill all"));
        button(ui, Kind::Secondary, Some(icon::STOP), l.t("Alle schließen", "Close all"));
        if button(ui, Kind::Secondary, Some(icon::PLAY), l.t("Starte alle", "Launch all")).clicked() {
            for server in &mut s.demo.servers {
                if matches!(server.state, ServerState::Stopped | ServerState::Crashed) {
                    server.state = ServerState::Starting;
                    server.sequence = Some((1, 4, 0.1));
                }
            }
        }
    });
    ui.add_space(4.0);

    let cols = if ui.available_width() > 1050.0 { 2 } else { 1 };
    let n = s.demo.servers.len();
    ui.columns(cols, |columns| {
        for i in 0..n {
            let col = &mut columns[i % cols];
            server_card(col, s, i);
            col.add_space(4.0);
        }
    });
}

fn client_card(ui: &mut Ui, s: &mut AppState) {
    let l = s.lang;
    let p = Palette::current(ui.ctx());
    let running = s.client.running;
    let edge = if running { p.success } else { p.neutral };
    status_card(ui, edge, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            widgets::icon_tile(ui, icon::GAME_CONTROLLER, p.accent, 52.0);
            ui.add_space(6.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Conan Exiles").font(theme::bold(18.0)).color(p.text));
                    widgets::chip(ui, Tone::Accent, s.edition.display_name());
                    if running {
                        pill(ui, Tone::Success, l.t("Läuft", "Running"), false);
                    } else {
                        pill(ui, Tone::Neutral, l.t("Läuft nicht", "Not running"), false);
                    }
                });
                ui.label(
                    RichText::new(format!("{}  D:\\SteamLibrary\\steamapps\\common\\Conan Exiles", icon::FOLDER))
                        .font(theme::regular(12.0))
                        .color(p.text_faint),
                );
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(format!("{}  {}", icon::CHECK_CIRCLE, l.t("Steam läuft", "Steam is running")))
                        .font(theme::regular(12.0))
                        .color(p.success),
                );
            });
        });
        if s.store.ui.display_process_performance {
            ui.add_space(8.0);
            client_load(ui, s);
        }
        ui.add_space(10.0);
        // In a narrow window the buttons get a row of their own.
        let narrow = ui.available_width() < 1000.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            let saves = s.demo.saves.clone();
            let lists = s.demo.modlists.clone();
            field(ui, l.t("Spiel-Speicherstand", "Game save"), |ui| {
                combo(ui, "client-save", &saves, &mut s.client.save, 220.0, !running)
            });
            field(ui, l.t("Mod-Liste", "Mod list"), |ui| {
                combo(ui, "client-mods", &lists, &mut s.client.modlist, 220.0, !running)
            });
            field(ui, "BattlEye", |ui| {
                ui.horizontal(|ui| {
                    ui.set_height(32.0);
                    widgets::toggle(ui, &mut s.client.battleye);
                })
            });
            if !narrow {
                ui.with_layout(Layout::right_to_left(Align::Max), |ui| client_actions(ui, s));
            }
        });
        if narrow {
            ui.add_space(8.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| client_actions(ui, s));
        }
    });
}

/// CPU, memory, peak and uptime of the game client (`ProcessStatsLight`), like the server cards show them.
fn client_load(ui: &mut Ui, s: &AppState) {
    let l = s.lang;
    let p = Palette::current(ui.ctx());
    let running = s.client.running;
    let stats = &s.demo.client_stats;
    let t = ui.input(|i| i.time);
    let (cpu, ram) = if running { (stats.cpu(t), stats.ram_gb(t)) } else { (Vec::new(), Vec::new()) };
    if running {
        // The values refresh every second, as the launcher tick does.
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(1000));
    }
    if !running {
        ui.label(
            RichText::new(format!(
                "{}  {}",
                icon::PULSE,
                l.t("Die Auslastung erscheint, sobald das Spiel läuft.", "The load shows as soon as the game runs.")
            ))
            .font(theme::regular(12.0))
            .color(p.text_faint),
        );
        return;
    }
    let dash = || "–".to_owned();
    let w = (ui.available_width() - 30.0) / 4.0;
    ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        let value = cpu.last().map(|c| format!("{c:.0} %")).unwrap_or_else(dash);
        metric(ui, w, icon::CPU, l.tr("CPU_CentralProcessorUnit"), &value, |ui| {
            widgets::sparkline(ui, &cpu, p.accent, vec2(w - 8.0, 22.0));
        });
        let value = ram.last().map(|g| l.size((*g * 1e9) as u64)).unwrap_or_else(dash);
        metric(ui, w, icon::MEMORY, l.tr("Memory"), &value, |ui| {
            widgets::sparkline_tight(ui, &ram, p.info, vec2(w - 8.0, 22.0));
        });
        let value = if running { l.size((stats.peak_gb * 1e9) as u64) } else { dash() };
        metric(ui, w, icon::ARROW_LINE_DOWN, l.tr("Peak"), &value, |ui| {
            if running {
                let used = ram.last().copied().unwrap_or_default() / stats.peak_gb.max(0.1);
                widgets::progress(ui, used, p.warning, w - 8.0);
            }
        });
        let value = if running { demo::duration(l, stats.uptime_min) } else { dash() };
        metric(ui, w, icon::CLOCK, l.tr("Uptime"), &value, |ui| {
            if running {
                ui.label(
                    RichText::new(format!("{} {}", l.tr("PID_ProcessID"), stats.pid))
                        .font(theme::regular(11.5))
                        .color(p.text_faint),
                );
            }
        });
    });
}

/// Launch, launch & connect, or kill the game.
fn client_actions(ui: &mut Ui, s: &mut AppState) {
    let l = s.lang;
    let running = s.client.running;
    if running {
        if button(ui, Kind::Danger, Some(icon::SKULL), l.t("Beenden", "Kill")).clicked() {
            s.client.running = false;
        }
    } else {
        if button(ui, Kind::Primary, Some(icon::PLAY), l.t("Spiel starten", "Launch game")).clicked() {
            s.client.running = true;
        }
        button(ui, Kind::Secondary, Some(icon::PLUGS_CONNECTED), l.t("Starten & verbinden", "Launch & connect"));
    }
}

fn state_tone(state: ServerState) -> (Tone, bool) {
    match state {
        ServerState::Online => (Tone::Success, false),
        ServerState::Starting => (Tone::Warning, true),
        ServerState::Stopped => (Tone::Neutral, false),
        ServerState::Crashed => (Tone::Danger, false),
    }
}

fn state_label(l: Lang, state: ServerState) -> &'static str {
    match state {
        ServerState::Online => "Online",
        ServerState::Starting => l.t("Startet", "Starting"),
        ServerState::Stopped => l.t("Gestoppt", "Stopped"),
        ServerState::Crashed => l.t("Abgestürzt", "Crashed"),
    }
}

fn server_card(ui: &mut Ui, s: &mut AppState, index: usize) {
    let l = s.lang;
    let p = Palette::current(ui.ctx());
    let saves = s.demo.server_saves.clone();
    let lists = s.demo.modlists.clone();
    let show_load = s.store.ui.display_process_performance;
    let server: &mut Server = &mut s.demo.servers[index];
    let (tone, pulse) = state_tone(server.state);
    let running = matches!(server.state, ServerState::Online | ServerState::Starting);
    // Stop, restart and pause ask first (ServerActionDelayDialogue); the flow runs after the card is drawn.
    let mut ask: Option<Ask> = None;

    status_card(ui, tone.color(p), |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing = vec2(10.0, 8.0);
        ui.horizontal(|ui| {
            caps(ui, &format!("{} {}", l.t("Instanz", "Instance"), server.instance));
            pill(ui, tone, state_label(l, server.state), pulse);
            if server.update_needed {
                widgets::chip(ui, Tone::Warning, &format!("{}  {}", icon::ARROW_LINE_DOWN, l.t("Update", "Update")));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                icon_button(ui, icon::DOTS_THREE_VERTICAL, l.t("Mehr", "More"));
            });
        });
        ui.label(RichText::new(server.name).font(theme::bold(19.0)).color(p.text));
        ui.label(
            RichText::new(format!(
                "{}  {}     {}  {} / {}     {}  RCon {}",
                icon::MAP_PIN,
                server.map,
                icon::GLOBE,
                server.ports.0,
                server.ports.1,
                icon::TERMINAL_WINDOW,
                server.ports.2
            ))
            .font(theme::regular(12.0))
            .color(p.text_muted),
        );
        ui.add_space(4.0);

        // Metrics.
        let w = (ui.available_width() - 30.0) / 4.0;
        ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            metric(
                ui,
                w,
                icon::USERS,
                l.t("Spieler", "Players"),
                &format!("{} / {}", server.players, server.max_players),
                |ui| {
                    let v = server.players as f32 / server.max_players.max(1) as f32;
                    widgets::progress(ui, v, p.info, w - 8.0);
                },
            );
            let uptime = if running { demo::duration(l, server.uptime_min) } else { "–".into() };
            metric(ui, w, icon::CLOCK, l.t("Betriebszeit", "Uptime"), &uptime, |_| {});
            if show_load {
                let cpu = server.cpu.last().map(|c| format!("{c:.0} %")).unwrap_or_else(|| "–".into());
                metric(ui, w, icon::CPU, "CPU", &cpu, |ui| {
                    widgets::sparkline(ui, &server.cpu, p.accent, vec2(w - 8.0, 22.0));
                });
                let ram = if server.ram_gb > 0.0 { l.size((server.ram_gb * 1e9) as u64) } else { "–".into() };
                metric(ui, w, icon::MEMORY, "RAM", &ram, |_| {});
            }
        });

        // What is going on right now.
        if let Some(c) = &server.countdown {
            ui.add_space(2.0);
            let title = format!("{} {}", l.t("Neustart in", "Restart in"), demo::clock(c.remaining_s));
            let text = format!(
                "{} {} · {}",
                l.t("Grund:", "Reason:"),
                l.t(c.reason.0, c.reason.1),
                l.t("Warnungen per RCon", "warnings via RCon")
            );
            banner(
                ui,
                p.warning,
                icon::TIMER,
                &title,
                &text,
                Some(1.0 - c.remaining_s as f32 / c.total_s as f32),
                300.0,
                |ui| {
                    button(ui, Kind::Ghost, Some(icon::X), l.t("Abbrechen", "Cancel"));
                    button(ui, Kind::Secondary, Some(icon::PAUSE), l.t("Verschieben", "Postpone"));
                },
            );
        }
        if let Some((step, steps, prog)) = server.sequence {
            ui.add_space(2.0);
            let title = match l {
                Lang::De => format!("Startsequenz · Schritt {step} von {steps}"),
                Lang::En | Lang::Fr => format!("Starting sequence · step {step} of {steps}"),
            };
            banner(
                ui,
                p.warning,
                icon::HOURGLASS,
                &title,
                l.t(
                    "Warte, bis der Server online ist (max. 10 min)",
                    "Waiting for the server to be online (max 10 min)",
                ),
                Some(prog),
                0.0,
                |_| {},
            );
        }
        if server.state == ServerState::Crashed {
            ui.add_space(2.0);
            banner(
                ui,
                p.danger,
                icon::WARNING,
                l.t("Abgestürzt um 13:58", "Crashed at 13:58"),
                l.t(
                    "Automatischer Neustart in 1 min · 1 von 3 in 15 min",
                    "Automatic restart in 1 min · 1 of 3 in 15 min",
                ),
                None,
                90.0,
                |ui| {
                    button(ui, Kind::Ghost, Some(icon::SCROLL), l.t("Log", "Log"));
                },
            );
        }

        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let half = ((ui.available_width() - 12.0) / 2.0).min(260.0);
            field(ui, l.t("Server-Speicherstand", "Server save"), |ui| {
                combo(ui, ("server-save", index), &saves, &mut server.save, half, !running)
            });
            field(ui, l.t("Mod-Liste", "Mod list"), |ui| {
                combo(ui, ("server-mods", index), &lists, &mut server.modlist, half, !running)
            });
        });

        let line_y = ui.cursor().top() + 4.0;
        let rect = ui.max_rect();
        ui.painter().line_segment(
            [egui::pos2(rect.left(), line_y), egui::pos2(rect.right(), line_y)],
            Stroke::new(1.0, p.border),
        );
        ui.add_space(10.0);

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            match server.state {
                ServerState::Online | ServerState::Starting => {
                    if button(ui, Kind::Secondary, Some(icon::STOP), l.t("Schließen", "Close")).clicked() {
                        ask = Some(Ask::Stop);
                    }
                    if button(ui, Kind::Secondary, Some(icon::ARROW_COUNTER_CLOCKWISE), l.t("Neustart", "Restart"))
                        .clicked()
                    {
                        ask = Some(Ask::Restart);
                    }
                    if button_enabled(
                        ui,
                        Kind::Ghost,
                        Some(icon::PAUSE),
                        l.t("Pause", "Pause"),
                        server.state == ServerState::Online,
                    )
                    .on_hover_text(l.tr("PauseRestartsTip"))
                    .clicked()
                    {
                        ask = Some(Ask::Pause(server.countdown.is_some()));
                    }
                    if button(ui, Kind::Danger, Some(icon::SKULL), "").on_hover_text(l.t("Beenden", "Kill")).clicked() {
                        server.state = ServerState::Stopped;
                        server.countdown = None;
                        server.sequence = None;
                    }
                }
                ServerState::Stopped | ServerState::Crashed => {
                    if button(ui, Kind::Primary, Some(icon::PLAY), l.t("Start", "Launch")).clicked() {
                        server.state = ServerState::Starting;
                        server.sequence = Some((1, 4, 0.1));
                    }
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                icon_button(ui, icon::CLIPBOARD_TEXT, l.t("Verbindungsinfo kopieren", "Copy connection info"));
                button_enabled(ui, Kind::Ghost, Some(icon::DOWNLOAD_SIMPLE), "", !running)
                    .on_hover_text(l.t("Mods dieser Instanz aktualisieren", "Update the mods of this instance"));
            });
        });
    });

    if let Some(ask) = ask {
        let instance = index;
        s.spawn(move |dialogs, events| async move {
            let event = match ask {
                Ask::Stop => dialogs
                    .delay(DelayRequest::stop(l, instance))
                    .await
                    .map(|delay| AppEvent::ServerCountdown { instance, restart: false, delay }),
                Ask::Restart => dialogs
                    .delay(DelayRequest::restart(l, instance))
                    .await
                    .map(|delay| AppEvent::ServerCountdown { instance, restart: true, delay }),
                Ask::Pause(countdown) => dialogs
                    .delay(DelayRequest::pause(l, instance, countdown))
                    .await
                    .map(|pause| AppEvent::ServerPause { instance, pause: (!pause.is_zero()).then_some(pause) }),
            };
            if let Some(event) = event {
                let _ = events.send(event);
            }
        });
    }
}

/// Which dialog a server card asks.
#[derive(Clone, Copy)]
enum Ask {
    Stop,
    Restart,
    /// Whether a countdown runs (then "only cancel" is offered).
    Pause(bool),
}

fn metric(ui: &mut Ui, width: f32, glyph: &str, label: &str, value: &str, extra: impl FnOnce(&mut Ui)) {
    let p = Palette::current(ui.ctx());
    ui.allocate_ui(vec2(width, 64.0), |ui| {
        ui.set_width(width);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                ui.label(RichText::new(glyph).size(13.0).color(p.text_faint));
                caps(ui, label);
            });
            ui.label(RichText::new(value).font(theme::semibold(15.0)).color(p.text));
            extra(ui);
        });
    });
}

#[allow(clippy::too_many_arguments)]
fn banner(
    ui: &mut Ui,
    color: egui::Color32,
    glyph: &str,
    title: &str,
    text: &str,
    progress: Option<f32>,
    actions_width: f32,
    actions: impl FnOnce(&mut Ui),
) {
    let p = Palette::current(ui.ctx());
    Frame::new()
        .fill(p.soft(color))
        .stroke(Stroke::new(1.0, crate::theme::tint(color, 0.25)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(glyph).size(20.0).color(color));
                let text_width = (ui.available_width() - actions_width).max(120.0);
                ui.allocate_ui_with_layout(vec2(text_width, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(RichText::new(title).font(theme::semibold(13.5)).color(p.text));
                    ui.add(
                        egui::Label::new(RichText::new(text).font(theme::regular(12.0)).color(p.text_muted)).truncate(),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), actions);
            });
            if let Some(v) = progress {
                ui.add_space(2.0);
                widgets::progress(ui, v, color, ui.available_width());
            }
        });
}

/// A combo box with the width of the design; disabled while the instance runs (as in the original).
pub fn combo(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    items: &[&str],
    selected: &mut usize,
    width: f32,
    enabled: bool,
) {
    ui.add_enabled_ui(enabled, |ui| {
        egui::ComboBox::from_id_salt(id)
            .width(width)
            .selected_text(RichText::new(*items.get(*selected).unwrap_or(&"–")).font(theme::regular(13.5)))
            .show_ui(ui, |ui| {
                for (i, item) in items.iter().enumerate() {
                    ui.selectable_value(selected, i, *item);
                }
            });
    });
}
