//! The "check security" list of the panel (port of `BotSecurityChecks.cs`). Pure: the input is a snapshot of what the
//! connected bot sees, so every case is tested. Items: Token, Settings, Guild, Roles, EveryoneRole, OtherGuilds,
//! AdministratorPermission, Channel, Connection.

use crate::connection::{BotCheckItem, BotCheckKind, BotCheckStatus};
use crate::input_rules::sanitize_for_log;
use crate::policy::BotConfigIssue;
use crate::token::redactor;
use std::collections::BTreeSet;

const NOT_CONNECTED: &str = "not connected";

/// What the bot may do in the admin channel (port of `BotChannelAccess`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BotChannelAccess {
    /// The bot knows the channel.
    pub exists: bool,
    /// It belongs to the configured server.
    pub in_guild: bool,
    /// The bot can see it.
    pub can_view: bool,
    /// The bot can write in it (in a thread: write in threads).
    pub can_send: bool,
    /// The bot can embed links.
    pub can_embed: bool,
}

/// What the connected bot sees of its server (port of `BotGuildSnapshot`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotGuildSnapshot {
    /// The server.
    pub guild_id: u64,
    /// Its name.
    pub guild_name: String,
    /// Its roles.
    pub role_ids: BTreeSet<u64>,
    /// Other servers the bot is on.
    pub other_guild_ids: Vec<u64>,
    /// The bot has administrator permission, `None` when its member is not known.
    pub bot_is_administrator: Option<bool>,
    /// The admin channel, `None` when none is set.
    pub admin_channel: Option<BotChannelAccess>,
    /// The latency of the gateway in ms (-1: unknown).
    pub latency_ms: i32,
}

/// The input of the check (port of `BotSecurityInput`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotSecurityInput {
    /// A token file exists.
    pub token_stored: bool,
    /// The token could be read.
    pub token_readable: bool,
    /// The problems of the settings.
    pub issues: Vec<BotConfigIssue>,
    /// The configured server.
    pub guild_id: u64,
    /// The allowed roles.
    pub role_ids: Vec<u64>,
    /// The admin channel (0: none).
    pub admin_channel_id: u64,
    /// The bot runs and has seen its server.
    pub connected: bool,
    /// The server as the connected bot sees it.
    pub live: Option<BotGuildSnapshot>,
}

/// The list of the panel (`Build`).
pub fn build_security_checks(input: &BotSecurityInput) -> Vec<BotCheckItem> {
    use BotCheckKind as K;
    use BotCheckStatus as S;
    let mut items = vec![if input.token_readable {
        BotCheckItem::new(K::Token, S::Ok, "")
    } else {
        BotCheckItem::new(K::Token, S::Error, if input.token_stored { "stored but not readable" } else { "not set" })
    }];
    if input.issues.is_empty() {
        items.push(BotCheckItem::new(K::Settings, S::Ok, ""));
    } else {
        for issue in &input.issues {
            let text = if issue.detail.is_empty() {
                issue.kind.to_string()
            } else {
                format!("{}: {}", issue.kind, issue.detail)
            };
            items.push(BotCheckItem::new(K::Settings, S::Error, clean(&text)));
        }
    }
    let live = if input.connected { input.live.as_ref() } else { None };
    let offline = if input.connected { "server not found" } else { NOT_CONNECTED };

    items.push(match live {
        Some(live) => BotCheckItem::new(K::Guild, S::Ok, clean(&live.guild_name)),
        None => BotCheckItem::new(K::Guild, if input.connected { S::Error } else { S::Warning }, offline),
    });
    // Every allowed role has to exist: a deleted role lets nobody in.
    items.push(if input.role_ids.is_empty() {
        BotCheckItem::new(K::Roles, S::Error, "no roles")
    } else if let Some(live) = live {
        let missing: Vec<String> =
            input.role_ids.iter().filter(|r| !live.role_ids.contains(r)).map(u64::to_string).collect();
        if missing.is_empty() {
            BotCheckItem::new(K::Roles, S::Ok, "")
        } else {
            BotCheckItem::new(K::Roles, S::Error, format!("missing: {}", missing.join(", ")))
        }
    } else {
        BotCheckItem::new(K::Roles, S::Warning, offline)
    });
    // @everyone has the ID of the server: the settings alone tell.
    items.push(if input.role_ids.iter().any(|r| *r == input.guild_id && *r != 0) {
        BotCheckItem::new(K::EveryoneRole, S::Error, input.guild_id.to_string())
    } else {
        BotCheckItem::new(K::EveryoneRole, S::Ok, "")
    });
    // The bot leaves other servers by itself; still being on one means that failed.
    items.push(match live {
        None => BotCheckItem::new(K::OtherGuilds, S::Warning, offline),
        Some(live) if live.other_guild_ids.is_empty() => BotCheckItem::new(K::OtherGuilds, S::Ok, ""),
        Some(live) => {
            let others: Vec<String> = live.other_guild_ids.iter().map(u64::to_string).collect();
            BotCheckItem::new(K::OtherGuilds, S::Error, others.join(", "))
        }
    });
    // The bot needs no administrator permission.
    items.push(match live.map(|l| l.bot_is_administrator) {
        None => BotCheckItem::new(K::AdministratorPermission, S::Warning, offline),
        Some(None) => BotCheckItem::new(K::AdministratorPermission, S::Warning, "unknown"),
        Some(Some(true)) => BotCheckItem::new(K::AdministratorPermission, S::Warning, "administrator"),
        Some(Some(false)) => BotCheckItem::new(K::AdministratorPermission, S::Ok, ""),
    });
    items.push(if input.admin_channel_id == 0 {
        BotCheckItem::new(K::Channel, S::Warning, "not set")
    } else {
        match live {
            None => BotCheckItem::new(K::Channel, S::Warning, offline),
            Some(live) => channel_item(live.admin_channel),
        }
    });
    items.push(if input.connected {
        let detail = match live {
            Some(live) if live.latency_ms >= 0 => format!("{} ms", live.latency_ms),
            _ => String::new(),
        };
        BotCheckItem::new(K::Connection, S::Ok, detail)
    } else {
        BotCheckItem::new(K::Connection, S::Warning, NOT_CONNECTED)
    });
    items
}

fn channel_item(access: Option<BotChannelAccess>) -> BotCheckItem {
    let error = |detail: &str| BotCheckItem::new(BotCheckKind::Channel, BotCheckStatus::Error, detail);
    match access {
        None => error("channel not found"),
        Some(a) if !a.exists => error("channel not found"),
        Some(a) if !a.in_guild => error("channel on another server"),
        Some(a) if !a.can_view => error("can not view the channel"),
        Some(a) if !a.can_send => error("can not send messages"),
        Some(a) if !a.can_embed => error("can not embed links"),
        Some(_) => BotCheckItem::new(BotCheckKind::Channel, BotCheckStatus::Ok, ""),
    }
}

fn clean(text: &str) -> String {
    sanitize_for_log(Some(&redactor::redact(Some(text))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::BotConfigIssueKind;
    use crate::token::tests::sample_token;

    const GUILD: u64 = 100_000_000_000_000_001;
    const ROLE: u64 = 300_000_000_000_000_001;
    const OTHER_ROLE: u64 = 300_000_000_000_000_002;
    const CHANNEL: u64 = 400_000_000_000_000_001;

    fn live() -> BotGuildSnapshot {
        BotGuildSnapshot {
            guild_id: GUILD,
            guild_name: "Test Server".into(),
            role_ids: [GUILD, ROLE, OTHER_ROLE].into_iter().collect(),
            other_guild_ids: vec![],
            bot_is_administrator: Some(false),
            admin_channel: Some(BotChannelAccess {
                exists: true,
                in_guild: true,
                can_view: true,
                can_send: true,
                can_embed: true,
            }),
            latency_ms: 42,
        }
    }

    fn input() -> BotSecurityInput {
        BotSecurityInput {
            token_stored: true,
            token_readable: true,
            issues: vec![],
            guild_id: GUILD,
            role_ids: vec![ROLE],
            admin_channel_id: CHANNEL,
            connected: true,
            live: Some(live()),
        }
    }

    fn item(items: &[BotCheckItem], kind: BotCheckKind) -> BotCheckItem {
        items.iter().find(|x| x.kind == kind).cloned().unwrap()
    }

    #[test]
    fn the_traffic_lights() {
        use BotCheckKind as K;
        use BotCheckStatus as S;
        let healthy = build_security_checks(&input());
        assert!(healthy.iter().all(|x| x.status == S::Ok) && healthy.len() == 9);
        assert!(item(&healthy, K::Connection).detail == "42 ms" && item(&healthy, K::Guild).detail == "Test Server");
        let token = sample_token();
        let offline = build_security_checks(&BotSecurityInput {
            token_stored: false,
            token_readable: false,
            connected: false,
            live: None,
            issues: vec![
                BotConfigIssue { kind: BotConfigIssueKind::NoRoles, detail: String::new() },
                BotConfigIssue { kind: BotConfigIssueKind::InvalidId, detail: format!("AllowedUserIds: 5 {token}") },
            ],
            ..input()
        });
        assert!(item(&offline, K::Token).status == S::Error && item(&offline, K::Token).detail == "not set");
        assert_eq!(offline.iter().filter(|x| x.kind == K::Settings && x.status == S::Error).count(), 2);
        for kind in [K::Guild, K::Roles, K::OtherGuilds, K::AdministratorPermission, K::Channel, K::Connection] {
            assert_eq!(item(&offline, kind).status, S::Warning, "{kind:?}");
        }
        assert!(offline.iter().all(|x| !x.detail.contains(&token)), "No check holds the token");
        let unreadable = build_security_checks(&BotSecurityInput { token_readable: false, ..input() });
        assert_eq!(item(&unreadable, K::Token).detail, "stored but not readable");
        let missing =
            build_security_checks(&BotSecurityInput { role_ids: vec![ROLE, 300_000_000_000_000_099], ..input() });
        assert!(
            item(&missing, K::Roles).status == S::Error
                && item(&missing, K::Roles).detail.contains("300000000000000099")
        );
        assert_eq!(
            item(&build_security_checks(&BotSecurityInput { role_ids: vec![], ..input() }), K::Roles).status,
            S::Error
        );
        assert_eq!(
            item(&build_security_checks(&BotSecurityInput { role_ids: vec![ROLE, GUILD], ..input() }), K::EveryoneRole)
                .status,
            S::Error
        );
        let everyone_offline =
            BotSecurityInput { role_ids: vec![ROLE, GUILD], connected: false, live: None, ..input() };
        assert_eq!(item(&build_security_checks(&everyone_offline), K::EveryoneRole).status, S::Error);
        let with = |change: fn(&mut BotGuildSnapshot)| {
            let mut snapshot = live();
            change(&mut snapshot);
            build_security_checks(&BotSecurityInput { live: Some(snapshot), ..input() })
        };
        assert_eq!(item(&with(|l| l.other_guild_ids = vec![5]), K::OtherGuilds).status, S::Error);
        assert_eq!(item(&with(|l| l.bot_is_administrator = Some(true)), K::AdministratorPermission).status, S::Warning);
        assert_eq!(item(&with(|l| l.bot_is_administrator = None), K::AdministratorPermission).status, S::Warning);
        let no_channel = build_security_checks(&BotSecurityInput { admin_channel_id: 0, ..input() });
        assert!(
            item(&no_channel, K::Channel).status == S::Warning && item(&no_channel, K::Channel).detail == "not set"
        );
        let all = BotChannelAccess { exists: true, in_guild: true, can_view: true, can_send: true, can_embed: true };
        for access in [
            BotChannelAccess { exists: false, in_guild: false, can_view: false, can_send: false, can_embed: false },
            BotChannelAccess { in_guild: false, ..all },
            BotChannelAccess { can_view: false, ..all },
            BotChannelAccess { can_send: false, ..all },
            BotChannelAccess { can_embed: false, ..all },
        ] {
            let mut snapshot = live();
            snapshot.admin_channel = Some(access);
            let items = build_security_checks(&BotSecurityInput { live: Some(snapshot), ..input() });
            assert_eq!(item(&items, K::Channel).status, S::Error, "{access:?}");
        }
        assert_eq!(
            item(&build_security_checks(&BotSecurityInput { live: None, ..input() }), K::Guild).status,
            S::Error
        );
    }
}
