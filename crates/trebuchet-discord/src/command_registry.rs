//! Turns the slash commands of the handler into the command tree Discord takes (port of
//! `DiscordNetCommandRegistrar.cs`), still as plain data. A path of two or three words becomes a sub command or a sub
//! command group ("restart postpone", "bot channel set"). Commands are registered for the one configured server only,
//! never globally, and never usable in direct messages; the transport registers them with the context flags first and
//! without them when Discord refuses (HTTP 400), then removes any global command.

use crate::handler::{BotOptionType, BotSlashCommand, BotSlashOption};
use crate::input_rules::{MAX_REASON_LENGTH, sanitize_for_log};
use crate::util::cut_utf16;
use regex::Regex;
use std::sync::LazyLock;

/// Text options are the reason of an action, which the bot cuts to this length anyway (`StringMaxLength`).
pub const STRING_MAX_LENGTH: usize = MAX_REASON_LENGTH;
const MAX_DESCRIPTION: usize = 100;

static NAME_PATTERN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z0-9_-]{1,32}$").expect("name"));

/// The kind of an option of a command definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandOptionKind {
    /// A sub command; its options follow.
    SubCommand,
    /// A group of sub commands.
    SubCommandGroup,
    /// A whole number with its range.
    Integer {
        /// Smallest value.
        min: Option<i64>,
        /// Largest value.
        max: Option<i64>,
    },
    /// A text of at most `max_length` characters.
    String {
        /// Longest text.
        max_length: usize,
    },
}

/// An option of a command (a sub command, a group or a value).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOptionDefinition {
    /// Its name.
    pub name: String,
    /// Its description (1 to 100 characters).
    pub description: String,
    /// What it is.
    pub kind: CommandOptionKind,
    /// Required (values only).
    pub required: bool,
    /// The options of a sub command or group.
    pub options: Vec<CommandOptionDefinition>,
}

/// A top level slash command, only on a server (context Guild, integration GuildInstall, not in direct messages).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandDefinition {
    /// Its name.
    pub name: String,
    /// Its description.
    pub description: String,
    /// Its options.
    pub options: Vec<CommandOptionDefinition>,
}

struct Node {
    name: String,
    leaf: Option<BotSlashCommand>,
    children: Vec<Node>,
}

/// The command tree of the slash commands (`BuildCommands`). Fails for a path Discord would refuse or that conflicts.
pub fn build_commands(commands: &[BotSlashCommand]) -> Result<Vec<CommandDefinition>, String> {
    let mut roots: Vec<Node> = Vec::new();
    for command in commands {
        let parts: Vec<&str> = command.path.split(' ').collect();
        if parts.is_empty() || parts.len() > 3 || parts.iter().any(|p| !NAME_PATTERN.is_match(p)) {
            return Err(format!("'{}' is no valid command path", command.path));
        }
        let mut level = &mut roots;
        let mut index = 0;
        loop {
            let part = parts[index];
            let position = match level.iter().position(|n| n.name == part) {
                Some(position) => position,
                None => {
                    level.push(Node { name: part.to_string(), leaf: None, children: Vec::new() });
                    level.len() - 1
                }
            };
            let node = &mut level[position];
            if index + 1 == parts.len() {
                if node.leaf.is_some() || !node.children.is_empty() {
                    return Err(format!("'{}' is defined twice or has sub commands", command.path));
                }
                node.leaf = Some(command.clone());
                break;
            }
            if let Some(leaf) = &node.leaf {
                return Err(format!("'{}' extends the command '{}'", command.path, leaf.path));
            }
            level = &mut node.children;
            index += 1;
        }
    }
    roots.iter().map(to_command).collect()
}

fn to_command(root: &Node) -> Result<CommandDefinition, String> {
    let options = match &root.leaf {
        Some(leaf) => options_of(&leaf.options)?,
        None => root.children.iter().map(sub_of).collect::<Result<_, _>>()?,
    };
    Ok(CommandDefinition { name: root.name.clone(), description: description_of(root), options })
}

fn sub_of(node: &Node) -> Result<CommandOptionDefinition, String> {
    let (kind, options) = match &node.leaf {
        Some(leaf) => (CommandOptionKind::SubCommand, options_of(&leaf.options)?),
        None => (CommandOptionKind::SubCommandGroup, node.children.iter().map(sub_of).collect::<Result<_, _>>()?),
    };
    Ok(CommandOptionDefinition {
        name: node.name.clone(),
        description: description_of(node),
        kind,
        required: false,
        options,
    })
}

// Required options come before optional ones (Discord demands it).
fn options_of(options: &[BotSlashOption]) -> Result<Vec<CommandOptionDefinition>, String> {
    let mut built: Vec<CommandOptionDefinition> = options.iter().map(option_of).collect::<Result<_, _>>()?;
    built.sort_by_key(|o| !o.required);
    Ok(built)
}

/// One value option (`OptionOf`).
pub fn option_of(option: &BotSlashOption) -> Result<CommandOptionDefinition, String> {
    if !NAME_PATTERN.is_match(option.name) {
        return Err(format!("'{}' is no valid option name", option.name));
    }
    let kind = match option.kind {
        BotOptionType::Integer => CommandOptionKind::Integer { min: option.min, max: option.max },
        BotOptionType::String => CommandOptionKind::String { max_length: STRING_MAX_LENGTH },
    };
    Ok(CommandOptionDefinition {
        name: option.name.to_string(),
        description: describe(option.description, option.name),
        kind,
        required: option.required,
        options: Vec::new(),
    })
}

// A group has no text of its own: the only command in it lends its text, else the names of its parts.
fn description_of(node: &Node) -> String {
    if let Some(leaf) = &node.leaf {
        return describe(leaf.description, &node.name);
    }
    let mut leaves = Vec::new();
    collect_leaves(node, &mut leaves);
    if leaves.len() == 1 {
        describe(leaves[0].description, &node.name)
    } else {
        let names: Vec<&str> = node.children.iter().map(|c| c.name.as_str()).collect();
        describe(&names.join(", "), &node.name)
    }
}

fn collect_leaves<'a>(node: &'a Node, out: &mut Vec<&'a BotSlashCommand>) {
    match &node.leaf {
        Some(leaf) => out.push(leaf),
        None => node.children.iter().for_each(|c| collect_leaves(c, out)),
    }
}

fn describe(text: &str, fallback: &str) -> String {
    let clean = sanitize_for_log(Some(text));
    let chosen = if clean.trim().is_empty() { fallback.to_string() } else { clean };
    cut_utf16(&chosen, MAX_DESCRIPTION).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::handler::slash_commands;

    fn option(
        name: &'static str,
        kind: BotOptionType,
        required: bool,
        min: Option<i64>,
        max: Option<i64>,
    ) -> BotSlashOption {
        BotSlashOption { name, description: "x", kind, required, min, max }
    }

    fn command(path: &'static str, options: Vec<BotSlashOption>) -> BotSlashCommand {
        BotSlashCommand { path, description: "Beschreibung", options }
    }

    #[test]
    fn paths_become_sub_commands() {
        let instance = || option("instance", BotOptionType::Integer, true, Some(0), Some(9));
        let commands = vec![
            command("status", vec![option("instance", BotOptionType::Integer, false, Some(0), Some(9))]),
            command(
                "restart postpone",
                vec![
                    instance(),
                    option("minutes", BotOptionType::Integer, true, Some(1), Some(1440)),
                    option("reason", BotOptionType::String, false, None, None),
                ],
            ),
            command("restart resume", vec![instance()]),
            command("restart now", vec![option("delay", BotOptionType::Integer, false, Some(0), Some(60)), instance()]),
            command("stop", vec![instance()]),
            command("start", vec![instance()]),
            command("update", vec![]),
            command("bot channel set", vec![]),
        ];
        let built = build_commands(&commands).unwrap();
        let names: Vec<&str> = built.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["status", "restart", "stop", "start", "update", "bot"]);
        assert!(built.iter().all(|c| !c.description.is_empty() && c.description.len() <= 100));
        let restart = built.iter().find(|c| c.name == "restart").unwrap();
        let subs: Vec<(&str, &CommandOptionKind)> =
            restart.options.iter().map(|o| (o.name.as_str(), &o.kind)).collect();
        assert_eq!(
            subs,
            [
                ("postpone", &CommandOptionKind::SubCommand),
                ("resume", &CommandOptionKind::SubCommand),
                ("now", &CommandOptionKind::SubCommand)
            ]
        );
        let postpone = &restart.options[0].options;
        assert!(postpone[0].kind == CommandOptionKind::Integer { min: Some(0), max: Some(9) } && postpone[0].required);
        assert!(
            postpone[1].kind == CommandOptionKind::Integer { min: Some(1), max: Some(1440) } && postpone[1].required
        );
        assert!(
            postpone[2].kind == CommandOptionKind::String { max_length: MAX_REASON_LENGTH } && !postpone[2].required
        );
        let now: Vec<&str> = restart.options[2].options.iter().map(|o| o.name.as_str()).collect();
        assert_eq!(now, ["instance", "delay"], "Required options come before optional ones");
        let bot = built.iter().find(|c| c.name == "bot").unwrap();
        assert!(bot.options.len() == 1 && bot.options[0].kind == CommandOptionKind::SubCommandGroup);
        assert!(
            bot.options[0].options.len() == 1
                && bot.options[0].options[0].name == "set"
                && bot.options[0].options[0].options.is_empty()
        );
        assert!(built.iter().find(|c| c.name == "update").unwrap().options.is_empty());
        for bad in [
            vec![command("Status", vec![])],
            vec![command("a b c d", vec![])],
            vec![command("restart", vec![]), command("restart now", vec![])],
            vec![command("restart now", vec![]), command("restart", vec![])],
            vec![command("stop", vec![]), command("stop", vec![])],
            vec![command("stop", vec![option("Instance", BotOptionType::Integer, true, None, None)])],
            vec![command("stop  now", vec![])],
        ] {
            assert!(build_commands(&bad).is_err(), "{:?}", bad.iter().map(|c| c.path).collect::<Vec<_>>());
        }
    }

    #[test]
    fn the_commands_of_the_handler() {
        let real = slash_commands();
        let built = build_commands(&real).unwrap();
        assert!(built.iter().any(|c| c.name == "updatecheck" && c.options.is_empty()));
        let delay = |path: &str| {
            real.iter().find(|c| c.path == path).unwrap().options.iter().find(|o| o.name == "delay").unwrap().max
        };
        assert!(delay("restart now") == Some(120) && delay("stop") == Some(60));
        assert_eq!(
            built.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            ["status", "restart", "stop", "start", "update", "updatecheck", "bot"]
        );
    }
}
