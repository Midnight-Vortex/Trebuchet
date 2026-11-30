//! Checks and cleans everything a user can type or pick (port of `BotInputRules.cs`). The bot never builds a command, a
//! path or a script from it: numbers are checked against a range, texts only go to the log and are cleaned of everything
//! that could break it. Lengths are counted in UTF-16 units like the C# original.

use crate::command::BotCommand;
use crate::policy::BotPolicy;
use crate::util::{cut_utf16, total_minutes};
use unicode_general_category::{GeneralCategory, get_general_category};

/// The longest reason of an action (`MaxReasonLength`).
pub const MAX_REASON_LENGTH: usize = 100;
/// The longest text for the log (`MaxLogTextLength`).
pub const MAX_LOG_TEXT_LENGTH: usize = 200;
/// A line of the audit channel (`MaxNoteLength`).
pub const MAX_NOTE_LENGTH: usize = 500;
/// The name a server instance gets in the messages of the bot (`MaxNameLength`).
pub const MAX_NAME_LENGTH: usize = 40;
/// The highest instance number Discord options and button IDs can carry (`MaxInstance`).
pub const MAX_INSTANCE: i32 = 99;

const RESTART_DELAYS: [i32; 8] = [0, 1, 5, 10, 15, 30, 60, 120];
const STOP_DELAYS: [i32; 7] = [0, 1, 5, 10, 15, 30, 60];

/// The longest warning time of a restart (two hours) or stop (one hour) started from Discord (`MaxDelayMinutes`).
pub fn max_delay_minutes(command: BotCommand) -> i32 {
    if command == BotCommand::RestartNow { 120 } else { 60 }
}

/// The warning times offered for a restart or stop; 0 is "right away" (`DelayChoices`).
pub fn delay_choices(command: BotCommand) -> &'static [i32] {
    if command == BotCommand::RestartNow { &RESTART_DELAYS } else { &STOP_DELAYS }
}

/// The picked value of the menu has to be one of the offered warning times (`TryParseDelayChoice`).
pub fn try_parse_delay_choice(value: Option<&str>, command: BotCommand) -> Option<i32> {
    if !matches!(command, BotCommand::RestartNow | BotCommand::Stop) {
        return None;
    }
    let value = value?;
    if value.is_empty() || value.len() > 3 || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let parsed: i32 = value.parse().ok()?;
    delay_choices(command).contains(&parsed).then_some(parsed)
}

/// A name for a server instance: one clean line of at most [`MAX_NAME_LENGTH`] characters without anything Discord would
/// turn into a mention, a link, a channel or formatting, and without the braces of the macros (`SanitizeName`).
pub fn sanitize_name(text: Option<&str>) -> String {
    let cleaned = clean(text, MAX_NAME_LENGTH * 3);
    let kept: String = cleaned.chars().filter(|c| !"{}<>@#[]`|*~\\:".contains(*c)).collect();
    // Taking characters out can leave two spaces next to each other.
    truncate(clean(Some(&kept), MAX_NAME_LENGTH * 3).trim(), MAX_NAME_LENGTH)
}

/// The server instance has to exist; the list shown in Discord is only a convenience (`TryParseInstance`).
pub fn try_parse_instance(value: i64, instance_count: i32) -> Option<i32> {
    (value >= 0 && value < instance_count as i64).then_some(value as i32)
}

/// Whole minutes between 1 and the maximum of the settings (`TryParseMinutes`).
pub fn try_parse_minutes(value: i64, policy: &BotPolicy) -> Option<i32> {
    (value >= 1 && (value as f64) <= total_minutes(policy.max_pause)).then_some(value as i32)
}

/// The picked value of the selection has to be one of the offered minutes (`TryParsePostponeChoice`).
pub fn try_parse_postpone_choice(value: Option<&str>, policy: &BotPolicy) -> Option<i32> {
    let value = value?;
    if value.is_empty() || value.len() > 5 || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let parsed: i32 = value.parse().ok()?;
    policy.postpone_choices.contains(&parsed).then_some(parsed)
}

/// A free text (the reason of an action): no control or invisible characters, no line breaks, no braces, at most
/// [`MAX_REASON_LENGTH`] characters (`SanitizeReason`).
pub fn sanitize_reason(text: Option<&str>) -> String {
    let cleaned = clean(text, MAX_REASON_LENGTH * 2).replace(['{', '}'], "");
    truncate(cleaned.trim(), MAX_REASON_LENGTH)
}

const LAUNCHER_REASON_PUNCTUATION: &str = ".,:-()?";

/// A reason that goes on to the launcher, where it ends up in its macros (warnings, webhook, RCon, REST, program
/// arguments): only letters, digits, spaces and `. , : - ( ) ?` stay, at most [`MAX_REASON_LENGTH`] characters
/// (`SanitizeLauncherReason`).
pub fn sanitize_launcher_reason(text: Option<&str>) -> String {
    let cleaned = clean(text, MAX_REASON_LENGTH * 4);
    // C# looks at UTF-16 units: a character outside the basic plane (two units) is never a letter there.
    let kept: String = cleaned
        .chars()
        .filter(|c| {
            c.len_utf16() == 1 && (is_letter_or_digit(*c) || *c == ' ' || LAUNCHER_REASON_PUNCTUATION.contains(*c))
        })
        .collect();
    truncate(clean(Some(&kept), MAX_REASON_LENGTH * 4).trim(), MAX_REASON_LENGTH)
}

/// A text for the log, e.g. a display name: one line, no way to fake a log line (`SanitizeForLog`).
pub fn sanitize_for_log(text: Option<&str>) -> String {
    truncate(clean(text, MAX_LOG_TEXT_LENGTH * 2).trim(), MAX_LOG_TEXT_LENGTH)
}

/// A line for the audit channel: like [`sanitize_for_log`], but long enough for a whole sentence (`SanitizeNote`).
pub fn sanitize_note(text: Option<&str>) -> String {
    truncate(clean(text, MAX_NOTE_LENGTH * 2).trim(), MAX_NOTE_LENGTH)
}

/// `char.IsLetterOrDigit`: the letter categories and decimal digits.
pub(crate) fn is_letter_or_digit(c: char) -> bool {
    matches!(
        get_general_category(c),
        GeneralCategory::UppercaseLetter
            | GeneralCategory::LowercaseLetter
            | GeneralCategory::TitlecaseLetter
            | GeneralCategory::ModifierLetter
            | GeneralCategory::OtherLetter
            | GeneralCategory::DecimalNumber
    )
}

/// `char.IsControl`.
pub(crate) fn is_control(c: char) -> bool {
    get_general_category(c) == GeneralCategory::Control
}

fn clean(text: Option<&str>, limit: usize) -> String {
    let Some(text) = text.filter(|t| !t.is_empty()) else {
        return String::new();
    };
    let mut out = String::with_capacity(text.len().min(limit * 4));
    let mut units = 0usize;
    let mut last_was_space = false;
    for c in text.chars() {
        if units >= limit {
            break;
        }
        match get_general_category(c) {
            // Control, format (zero width, text direction), line/paragraph separators, unassigned, private use.
            GeneralCategory::Control
            | GeneralCategory::Format
            | GeneralCategory::LineSeparator
            | GeneralCategory::ParagraphSeparator
            | GeneralCategory::Unassigned
            | GeneralCategory::PrivateUse
            | GeneralCategory::Surrogate => {
                // Line breaks and tabs still separate words.
                if matches!(c, '\n' | '\r' | '\t') && !last_was_space {
                    out.push(' ');
                    units += 1;
                    last_was_space = true;
                }
            }
            GeneralCategory::SpaceSeparator => {
                if !last_was_space {
                    out.push(' ');
                    units += 1;
                    last_was_space = true;
                }
            }
            _ => {
                out.push(c);
                units += c.len_utf16();
                last_was_space = false;
            }
        }
    }
    out
}

fn truncate(text: &str, length: usize) -> String {
    cut_utf16(text, length).trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::utf16_len;

    #[test]
    fn warning_times_are_those_of_the_dialog() {
        assert_eq!(delay_choices(BotCommand::RestartNow), &[0, 1, 5, 10, 15, 30, 60, 120]);
        assert_eq!(delay_choices(BotCommand::Stop), &[0, 1, 5, 10, 15, 30, 60]);
        assert_eq!(max_delay_minutes(BotCommand::RestartNow), 120);
        assert_eq!(max_delay_minutes(BotCommand::Stop), 60);
        assert_eq!(try_parse_delay_choice(Some("0"), BotCommand::Stop), Some(0));
        assert_eq!(try_parse_delay_choice(Some("120"), BotCommand::RestartNow), Some(120));
        for (value, command) in [
            (Some("120"), BotCommand::Stop),
            (Some("7"), BotCommand::Stop),
            (Some("5"), BotCommand::Postpone),
            (None, BotCommand::Stop),
            (Some(""), BotCommand::Stop),
            (Some("-1"), BotCommand::Stop),
            (Some("1e1"), BotCommand::Stop),
            (Some("5 "), BotCommand::Stop),
            (Some("٣"), BotCommand::Stop),
        ] {
            assert_eq!(try_parse_delay_choice(value, command), None, "{value:?}");
        }
    }

    #[test]
    fn server_names_are_one_short_clean_line() {
        assert_eq!(
            sanitize_name(Some("  Haupt <@123> [Server] `x` |y| *z* ~w~ \\ {a} #b :c:  ")),
            "Haupt 123 Server x y z w a b c"
        );
        assert_eq!(sanitize_name(None), "");
        assert_eq!(sanitize_name(Some("<>@")), "");
        assert_eq!(utf16_len(&sanitize_name(Some(&"n".repeat(100)))), MAX_NAME_LENGTH);
        assert_eq!(sanitize_name(Some("A\nB\u{202E}C\u{200B}D")), "A BCD");
        assert_eq!(sanitize_name(Some("Haupt_Server (1) - Süd")), "Haupt_Server (1) - Süd");
    }

    #[test]
    fn instances_and_reasons() {
        assert_eq!(try_parse_instance(0, 2), Some(0));
        assert!(try_parse_instance(1, 2).is_some());
        assert!(
            try_parse_instance(2, 2).is_none()
                && try_parse_instance(-1, 2).is_none()
                && try_parse_instance(i64::MAX, 2).is_none()
        );
        assert_eq!(sanitize_reason(Some("Event {servername}\r\nstarts")), "Event servername starts");
        assert_eq!(sanitize_reason(Some("a\u{202E}b\u{200B}c\u{0000}d")), "abcd");
        assert_eq!(sanitize_reason(Some("   a   b   ")), "a b");
        assert_eq!(sanitize_reason(None), "");
        assert_eq!(sanitize_reason(Some("{}")), "");
        assert_eq!(utf16_len(&sanitize_reason(Some(&"x".repeat(500)))), MAX_REASON_LENGTH);
        let surrogates = sanitize_reason(Some(&("x".repeat(MAX_REASON_LENGTH - 1) + "😀😀")));
        assert!(utf16_len(&surrogates) <= MAX_REASON_LENGTH);
        assert!(!sanitize_for_log(Some("a\nb\r\nc")).contains('\n'));
        assert_eq!(utf16_len(&sanitize_for_log(Some(&"y".repeat(500)))), MAX_LOG_TEXT_LENGTH);
        assert_eq!(sanitize_note(Some(&"a".repeat(300))).len(), 300);
        assert_eq!(sanitize_note(Some(&"a".repeat(900))).len(), MAX_NOTE_LENGTH);
    }

    #[test]
    fn launcher_reasons_are_plain_words() {
        let cases = [
            ("x\" & calc.exe & \"", "x calc.exe"),
            (
                "@everyone <@&123456789012345678> | $(whoami) `id` ; %PATH% ^ ~ #",
                "everyone 123456789012345678 (whoami) id PATH",
            ),
            ("\", \"admin\": true, [click](http://evil.example)", ", admin: true, click(http:evil.example)"),
            (
                "Wartung am Abend (Mod-Update), bitte nicht stören: Jörg ist ß-dran?",
                "Wartung am Abend (Mod-Update), bitte nicht stören: Jörg ist ß-dran?",
            ),
            ("{servername}\r\nzwei   drei\u{202e}\u{200b}", "servername zwei drei"),
        ];
        for (input, expected) in cases {
            assert_eq!(sanitize_launcher_reason(Some(input)), expected);
        }
        assert_eq!(sanitize_launcher_reason(Some(&"x".repeat(500))).len(), MAX_REASON_LENGTH);
        assert!(sanitize_launcher_reason(None).is_empty() && sanitize_launcher_reason(Some("   ")).is_empty());
        assert!(sanitize_launcher_reason(Some("&|;")).is_empty());
    }
}
