//! Value ranges the settings panels allow (the `IntField`, `IntSliderField` and `DurationField` arguments of
//! `Trebuchet/ViewModels/Panels/*Panel.cs`). The files themselves may hold other values; these are for the GUI.

use crate::dotnet::TimeSpan;
use std::ops::RangeInclusive;

/// `ClientProfile.AddedTexturePool`: slider 0 to 4000, step [`ADDED_TEXTURE_POOL_STEP`].
pub const ADDED_TEXTURE_POOL: RangeInclusive<i32> = 0..=4000;
/// Step of the texture pool slider.
pub const ADDED_TEXTURE_POOL_STEP: i32 = 100;
/// `ClientProfile.ConfiguredInternetSpeed`: slider 10000 to 100000, step [`CONFIGURED_INTERNET_SPEED_STEP`].
pub const CONFIGURED_INTERNET_SPEED: RangeInclusive<i32> = 10_000..=100_000;
/// Step of the internet speed slider.
pub const CONFIGURED_INTERNET_SPEED_STEP: i32 = 1000;
/// `ServerProfile.MaxPlayers`.
pub const MAX_PLAYERS: RangeInclusive<i32> = 0..=i32::MAX;
/// `ServerProfile.ZombieCheckSeconds`: at least 30.
pub const ZOMBIE_CHECK_SECONDS: RangeInclusive<i32> = 30..=i32::MAX;
/// `ServerProfile.AutoRestartMaxPerDay` (0: unlimited).
pub const AUTO_RESTART_MAX_PER_DAY: RangeInclusive<i32> = 0..=i32::MAX;
/// `ServerProfile.AutoRestartMinUptime`: at least 10 minutes.
pub const AUTO_RESTART_MIN_UPTIME: RangeInclusive<TimeSpan> = TimeSpan::from_minutes(10)..=TimeSpan::MAX;
/// `ServerProfile.BackupLimitDays`.
pub const BACKUP_LIMIT_DAYS: RangeInclusive<i32> = 1..=3650;
/// `ServerProfile.MaximumTickRate`.
pub const MAXIMUM_TICK_RATE: RangeInclusive<i32> = 1..=i32::MAX;
/// `ServerProfile.RConPort`.
pub const RCON_PORT: RangeInclusive<i32> = 0..=65535;
/// `ServerProfile.RConMaxKarma`.
pub const RCON_MAX_KARMA: RangeInclusive<i32> = 0..=i32::MAX;
/// `ServerProfile.ThrallMaxRelevantDistance` (0: not written).
pub const THRALL_MAX_RELEVANT_DISTANCE: RangeInclusive<i32> =
    0..=crate::ServerProfile::THRALL_MAX_RELEVANT_DISTANCE_MAXIMUM;
/// `ClientConnection.Port` (edited inline in the client panel).
pub const CONNECTION_PORT: RangeInclusive<i32> = 0..=65535;
/// `Config.UpdateCheckFrequency`: at least 5 minutes.
pub const UPDATE_CHECK_FREQUENCY: RangeInclusive<TimeSpan> = TimeSpan::from_minutes(5)..=TimeSpan::MAX;
/// `Config.UpdateRestartCountdown`: 0 to 6 hours.
pub const UPDATE_RESTART_COUNTDOWN: RangeInclusive<TimeSpan> =
    TimeSpan::ZERO..=crate::Config::UPDATE_RESTART_COUNTDOWN_MAXIMUM;
/// `Config.MaxDownloads`: slider 1 to 16, step 1.
pub const MAX_DOWNLOADS: RangeInclusive<i32> = 1..=16;
