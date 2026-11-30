//! The state of a server as the bot shows it and the status message built from it (port of `BotStatusMessage.cs`): one
//! embed per server, colour by state, a few fields and the buttons that fit the state. Plain data; the Discord layer turns
//! it into the real embed.

use crate::command::BotCommand;
use crate::questions::custom_id;
use crate::texts::BotTexts;
use crate::util::{UtcTime, unix_seconds};
use std::fmt;

/// The state of a server (port of `BotServerState`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BotServerState {
    /// Not running.
    Stopped,
    /// On its way up.
    Starting,
    /// Online (its game log says so).
    Online,
    /// Going down.
    Stopping,
    /// The last process crashed.
    Crashed,
}

impl fmt::Display for BotServerState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

/// What is going to happen to a running server (port of `BotPendingAction`). Decides the label of the postpone button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BotPendingAction {
    /// Nothing.
    None,
    /// A restart.
    Restart,
    /// A stop.
    Stop,
    /// A restart for an update.
    Update,
}

/// The state of a server instance as the bot shows it (port of `BotServerStatus`). No paths, addresses or passwords.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotServerStatus {
    /// The instance number.
    pub instance: i32,
    /// The name of the server (cleaned).
    pub name: String,
    /// The state.
    pub state: BotServerState,
    /// Players online.
    pub players: i32,
    /// Slots.
    pub max_players: i32,
    /// When the process started.
    pub started: Option<UtcTime>,
    /// What is about to happen.
    pub pending: BotPendingAction,
    /// When it happens.
    pub pending_at: Option<UtcTime>,
    /// The automatic restarts are paused until then.
    pub paused_until: Option<UtcTime>,
    /// The server is going down to be started again.
    pub restarting: bool,
    /// A countdown with warnings to the players runs: it can be cancelled.
    pub countdown: bool,
    /// That countdown is a restart the schedule or an update started on its own.
    pub automatic: bool,
    /// A starting or stopping sequence that is no countdown runs, or a stop or restart without countdown is under way.
    pub sequence: bool,
    /// When somebody cancelled the countdown (until a new one begins).
    pub cancelled_at: Option<UtcTime>,
}

impl BotServerStatus {
    /// A status with the flags off (the positional constructor of the C# record).
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        instance: i32,
        name: impl Into<String>,
        state: BotServerState,
        players: i32,
        max_players: i32,
        started: Option<UtcTime>,
        pending: BotPendingAction,
        pending_at: Option<UtcTime>,
        paused_until: Option<UtcTime>,
    ) -> Self {
        Self {
            instance,
            name: name.into(),
            state,
            players,
            max_players,
            started,
            pending,
            pending_at,
            paused_until,
            restarting: false,
            countdown: false,
            automatic: false,
            sequence: false,
            cancelled_at: None,
        }
    }
}

/// The colours Discord offers for buttons (port of `BotButtonStyle`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BotButtonStyle {
    /// Green.
    Success,
    /// Red.
    Danger,
    /// Blue.
    Primary,
    /// Grey.
    Secondary,
}

/// A button of the status message (port of `BotButton`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotButton {
    /// `tb1:a:<name>:<instance>`.
    pub custom_id: String,
    /// The text.
    pub label: String,
    /// The colour.
    pub style: BotButtonStyle,
    /// What it does.
    pub command: BotCommand,
    /// Greyed out (the server is changing its state).
    pub disabled: bool,
}

/// A field of an embed (port of `BotField`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotField {
    /// Name.
    pub name: String,
    /// Value.
    pub value: String,
    /// Next to the others.
    pub inline: bool,
}

impl BotField {
    fn new(name: &str, value: impl Into<String>, inline: bool) -> Self {
        Self { name: name.into(), value: value.into(), inline }
    }
}

/// The embed of a server (port of `BotStatusMessage`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotStatusMessage {
    /// "Name · Instanz 0".
    pub title: String,
    /// RGB.
    pub color: u32,
    /// The fields.
    pub fields: Vec<BotField>,
    /// The buttons below it.
    pub buttons: Vec<BotButton>,
    /// The footer.
    pub footer: String,
    /// When the state was read; Discord shows it next to the footer.
    pub updated: Option<UtcTime>,
}

impl BotStatusMessage {
    /// A note without buttons that replaces an old status message (moved channel, no longer managed).
    pub fn note(title: &str, footer: &str, updated: Option<UtcTime>) -> Self {
        Self {
            title: title.into(),
            color: 0x95A5A6,
            fields: Vec::new(),
            buttons: Vec::new(),
            footer: footer.into(),
            updated,
        }
    }
}

/// Green: online, nothing planned.
pub const GREEN: u32 = 0x2ECC71;
/// Yellow: starting, stopping or something pending.
pub const YELLOW: u32 = 0xF1C40F;
/// Red: stopped or crashed.
pub const RED: u32 = 0xE74C3C;
/// Blue: postponed.
pub const BLUE: u32 = 0x3498DB;

/// Builds the status message of a server (port of `BotStatusMessageBuilder.Build`). The buttons always fit the state,
/// whatever the command switches say: the message is the same for everybody, every click is checked.
pub fn build_status_message(status: &BotServerStatus, texts: &BotTexts, now: UtcTime) -> BotStatusMessage {
    let mut fields = vec![BotField::new(texts.state_field, state_text(status.state, texts), true)];
    if status.state == BotServerState::Online {
        fields.push(BotField::new(
            texts.players_field,
            format!("{} / {}", status.players.max(0), status.max_players.max(0)),
            true,
        ));
    }
    if matches!(status.state, BotServerState::Online | BotServerState::Starting)
        && let Some(started) = status.started
    {
        fields.push(BotField::new(texts.uptime_field, relative(started), true));
    }
    if status.pending != BotPendingAction::None && status.state == BotServerState::Online {
        let planned = planned_text(status.pending, texts);
        let value = match status.pending_at {
            Some(at) => format!("{planned} {}", relative(at)),
            None => planned.to_string(),
        };
        fields.push(BotField::new(texts.planned_field, value, false));
    }
    if let Some(paused) = status.paused_until.filter(|p| *p > now) {
        fields.push(BotField::new(texts.postponed_field, clock(paused), false));
    }
    BotStatusMessage {
        title: format!("{} · {} {}", status.name, texts.instance, status.instance),
        color: color_of(status, now),
        fields,
        buttons: buttons_of(status, texts, now),
        footer: texts.updated_footer.to_string(),
        updated: Some(now),
    }
}

/// The colour of the embed (`ColorOf`). Postponed wins over pending.
pub fn color_of(status: &BotServerStatus, now: UtcTime) -> u32 {
    match status.state {
        BotServerState::Stopped | BotServerState::Crashed => RED,
        BotServerState::Starting | BotServerState::Stopping => YELLOW,
        BotServerState::Online => {
            if status.paused_until.is_some_and(|p| p > now) {
                BLUE
            } else if status.pending != BotPendingAction::None {
                YELLOW
            } else {
                GREEN
            }
        }
    }
}

fn buttons_of(status: &BotServerStatus, texts: &BotTexts, now: UtcTime) -> Vec<BotButton> {
    let mut buttons = Vec::new();
    let mut add = |command: BotCommand, label: &str, style: BotButtonStyle, disabled: bool| {
        if let Some(id) = custom_id::for_action(command, status.instance) {
            buttons.push(BotButton { custom_id: id, label: label.into(), style, command, disabled });
        }
    };
    match status.state {
        BotServerState::Stopped | BotServerState::Crashed => {
            add(BotCommand::Start, texts.start, BotButtonStyle::Success, false)
        }
        BotServerState::Starting | BotServerState::Online => {
            add(BotCommand::RestartNow, texts.restart, BotButtonStyle::Primary, false);
            add(BotCommand::Stop, texts.stop, BotButtonStyle::Danger, false);
            if status.pending != BotPendingAction::None {
                add(BotCommand::Postpone, postpone_label(status.pending, texts), BotButtonStyle::Secondary, false);
            }
            if status.countdown && status.pending != BotPendingAction::None {
                add(BotCommand::Cancel, cancel_label(status.pending, texts), BotButtonStyle::Secondary, false);
            }
            if status.paused_until.is_some_and(|p| p > now) {
                add(BotCommand::Resume, texts.resume, BotButtonStyle::Secondary, false);
            }
        }
        // Nothing to click until it is down: the button of the next step waits greyed out.
        BotServerState::Stopping => add(BotCommand::Start, texts.start, BotButtonStyle::Success, true),
    }
    // Not about this server alone: the check asks Steam about the mods and the server build and installs nothing.
    add(BotCommand::CheckUpdates, texts.check_updates, BotButtonStyle::Secondary, false);
    buttons
}

fn postpone_label(pending: BotPendingAction, texts: &BotTexts) -> &'static str {
    match pending {
        BotPendingAction::Stop => texts.postpone_stop,
        BotPendingAction::Update => texts.postpone_update,
        _ => texts.postpone_restart,
    }
}

fn cancel_label(pending: BotPendingAction, texts: &BotTexts) -> &'static str {
    match pending {
        BotPendingAction::Stop => texts.cancel_stop,
        BotPendingAction::Update => texts.cancel_update,
        _ => texts.cancel_restart,
    }
}

fn planned_text(pending: BotPendingAction, texts: &BotTexts) -> &'static str {
    match pending {
        BotPendingAction::Stop => texts.planned_stop,
        BotPendingAction::Update => texts.planned_update,
        _ => texts.planned_restart,
    }
}

/// The text of a state (`StateText`).
pub fn state_text(state: BotServerState, texts: &BotTexts) -> &'static str {
    match state {
        BotServerState::Online => texts.state_online,
        BotServerState::Starting => texts.state_starting,
        BotServerState::Stopping => texts.state_stopping,
        BotServerState::Crashed => texts.state_crashed,
        BotServerState::Stopped => texts.state_stopped,
    }
}

/// Discord shows these in the time zone and language of every reader.
fn relative(time: UtcTime) -> String {
    format!("<t:{}:R>", unix_seconds(time))
}

fn clock(time: UtcTime) -> String {
    format!("<t:{}:t>", unix_seconds(time))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::questions::custom_id;
    use chrono::{TimeDelta, TimeZone, Utc};

    fn t0() -> UtcTime {
        Utc.with_ymd_and_hms(2026, 10, 23, 12, 0, 0).unwrap()
    }

    fn online() -> BotServerStatus {
        BotServerStatus::new(
            1,
            "Exiled Lands",
            BotServerState::Online,
            12,
            40,
            Some(t0() - TimeDelta::hours(3)),
            BotPendingAction::None,
            None,
            None,
        )
    }

    fn commands(message: &BotStatusMessage) -> Vec<BotCommand> {
        message.buttons.iter().map(|b| b.command).collect()
    }

    #[test]
    fn a_healthy_server() {
        let t0 = t0();
        let message = build_status_message(&online(), &BotTexts::GERMAN, t0);
        assert_eq!(message.color, GREEN);
        assert_eq!(commands(&message), [BotCommand::RestartNow, BotCommand::Stop, BotCommand::CheckUpdates]);
        assert!(message.buttons.iter().all(|b| !b.disabled));
        assert!(message.updated == Some(t0) && message.footer == "Aktualisiert");
        assert!(message.title.contains("Exiled Lands"));
        assert!(message.fields.iter().any(|f| f.name == "Spieler" && f.value == "12 / 40"));
        let unix = (t0 - TimeDelta::hours(3)).timestamp();
        assert!(message.fields.iter().any(|f| f.name == "Läuft" && f.value == format!("<t:{unix}:R>")));
    }

    #[test]
    fn pending_postponed_and_countdowns() {
        let t0 = t0();
        for (pending, label) in [
            (BotPendingAction::Restart, "Neustart verschieben"),
            (BotPendingAction::Stop, "Stopp verschieben"),
            (BotPendingAction::Update, "Update verschieben"),
        ] {
            let status = BotServerStatus { pending, pending_at: Some(t0 + TimeDelta::minutes(10)), ..online() };
            let planned = build_status_message(&status, &BotTexts::GERMAN, t0);
            let button = planned.buttons.iter().find(|b| b.command == BotCommand::Postpone).unwrap();
            assert!(planned.buttons.len() == 4 && button.style == BotButtonStyle::Secondary && button.label == label);
            assert!(planned.color == YELLOW && planned.fields.iter().any(|f| f.name == "Geplant"));
            let parsed = custom_id::parse(Some(&button.custom_id), 4).unwrap();
            assert!(parsed.command == BotCommand::Postpone && parsed.instance == 1);
        }
        let restart = BotServerStatus { pending: BotPendingAction::Restart, ..online() };
        let english = build_status_message(&restart, &BotTexts::ENGLISH, t0);
        assert_eq!(
            english.buttons.iter().find(|b| b.command == BotCommand::Postpone).unwrap().label,
            "Postpone restart"
        );
        let put_off = BotServerStatus { paused_until: Some(t0 + TimeDelta::hours(1)), ..restart.clone() };
        let message = build_status_message(&put_off, &BotTexts::GERMAN, t0);
        assert_eq!(message.color, BLUE);
        assert_eq!(
            commands(&message),
            [
                BotCommand::RestartNow,
                BotCommand::Stop,
                BotCommand::Postpone,
                BotCommand::Resume,
                BotCommand::CheckUpdates
            ]
        );
        for (pending, label) in [
            (BotPendingAction::Restart, "Neustart abbrechen"),
            (BotPendingAction::Stop, "Stopp abbrechen"),
            (BotPendingAction::Update, "Update abbrechen"),
        ] {
            let status =
                BotServerStatus { pending, pending_at: Some(t0 + TimeDelta::minutes(10)), countdown: true, ..online() };
            let counting = build_status_message(&status, &BotTexts::GERMAN, t0);
            assert_eq!(
                commands(&counting),
                [
                    BotCommand::RestartNow,
                    BotCommand::Stop,
                    BotCommand::Postpone,
                    BotCommand::Cancel,
                    BotCommand::CheckUpdates
                ]
            );
            let cancel = counting.buttons.iter().find(|b| b.command == BotCommand::Cancel).unwrap();
            assert!(cancel.style == BotButtonStyle::Secondary && cancel.label == label);
        }
        let planned_only = BotServerStatus { pending_at: Some(t0 + TimeDelta::minutes(10)), ..restart.clone() };
        assert!(
            build_status_message(&planned_only, &BotTexts::GERMAN, t0)
                .buttons
                .iter()
                .all(|b| b.command != BotCommand::Cancel)
        );
        let countdown_only = BotServerStatus { countdown: true, ..online() };
        assert!(
            build_status_message(&countdown_only, &BotTexts::GERMAN, t0)
                .buttons
                .iter()
                .all(|b| b.command != BotCommand::Cancel)
        );
        let paused = BotServerStatus { paused_until: Some(t0 + TimeDelta::hours(1)), ..online() };
        let paused_message = build_status_message(&paused, &BotTexts::GERMAN, t0);
        assert!(paused_message.color == BLUE && paused_message.fields.iter().any(|f| f.name == "Verschoben bis"));
        assert_eq!(
            commands(&paused_message),
            [BotCommand::RestartNow, BotCommand::Stop, BotCommand::Resume, BotCommand::CheckUpdates]
        );
        let over = BotServerStatus { paused_until: Some(t0 - TimeDelta::minutes(1)), ..online() };
        assert!(
            build_status_message(&over, &BotTexts::GERMAN, t0).buttons.iter().all(|b| b.command != BotCommand::Resume)
        );
        let full = build_status_message(&restart, &BotTexts::GERMAN, t0);
        let styles: Vec<_> = full.buttons.iter().map(|b| (b.command, b.style)).collect();
        assert_eq!(
            styles,
            [
                (BotCommand::RestartNow, BotButtonStyle::Primary),
                (BotCommand::Stop, BotButtonStyle::Danger),
                (BotCommand::Postpone, BotButtonStyle::Secondary),
                (BotCommand::CheckUpdates, BotButtonStyle::Secondary)
            ]
        );
    }

    #[test]
    fn stopped_crashed_and_changing_servers() {
        let t0 = t0();
        let stopped = build_status_message(
            &BotServerStatus { state: BotServerState::Stopped, players: 0, started: None, ..online() },
            &BotTexts::GERMAN,
            t0,
        );
        assert!(
            stopped.color == RED && stopped.buttons.len() == 2 && !stopped.fields.iter().any(|f| f.name == "Spieler")
        );
        assert!(
            stopped.buttons[0].command == BotCommand::Start
                && stopped.buttons[0].style == BotButtonStyle::Success
                && !stopped.buttons[0].disabled
        );
        let crashed = build_status_message(
            &BotServerStatus { state: BotServerState::Crashed, ..online() },
            &BotTexts::GERMAN,
            t0,
        );
        assert!(crashed.color == RED && crashed.buttons[0].command == BotCommand::Start);
        let stopping = build_status_message(
            &BotServerStatus { state: BotServerState::Stopping, ..online() },
            &BotTexts::GERMAN,
            t0,
        );
        assert!(
            stopping.color == YELLOW
                && stopping.buttons.len() == 2
                && stopping.buttons[0].disabled
                && !stopping.buttons[1].disabled
        );
        let starting = build_status_message(
            &BotServerStatus { state: BotServerState::Starting, ..online() },
            &BotTexts::GERMAN,
            t0,
        );
        assert!(
            starting.color == YELLOW && starting.buttons.len() == 3 && starting.buttons.iter().all(|b| !b.disabled)
        );
    }
}
