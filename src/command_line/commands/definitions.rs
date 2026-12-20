//! Command definitions
//! Declarative registry of all editor commands

use crate::action::EditorAction;
use crate::command_line::commands::registry::MatchResult;
use crate::command_line::commands::types::{ParsedCommand, SplitSubcommand};
use crate::command_line::settings::registry::SettingsRegistry;
use crate::command_line::settings::resolver::SettingsResolver;
use crate::split::navigation::Direction;
use crate::state::UserSettings;

/// Function pointer type for command factories
type CommandFactory = fn(&SettingsRegistry<UserSettings>, &[&str], usize) -> ParsedCommand;

/// What kind of argument completion a command supports
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CompletionHint {
    None,
    /// Both files and directories (e.g. :edit, :write)
    FilePath,
    /// Directories only (e.g. :file)
    Directory,
    Setting,
    /// Document-local settings (e.g. :setlocal)
    LocalSetting,
}

/// Descriptor for a command
#[derive(Clone, Copy)]
pub(super) struct CommandDescriptor {
    pub(super) name: &'static str,
    pub(super) aliases: &'static [&'static str],
    pub(super) description: &'static str,
    pub(super) factory: Option<CommandFactory>,
    pub(super) subcommands: &'static [Self],
    pub(super) completion: CompletionHint,
    /// Prefix required before subcommand tokens (e.g. ":" for `:split :left`)
    pub(super) subcommand_prefix: &'static str,
}

// Factory functions

const fn parse_quit(
    _registry: &SettingsRegistry<UserSettings>,
    _args: &[&str],
    bangs: usize,
) -> ParsedCommand {
    ParsedCommand::Quit { bangs }
}

fn path_arg(args: &[&str]) -> Option<String> {
    if args.is_empty() {
        return None;
    }
    Some(args.join(" "))
}

fn parse_write(
    _registry: &SettingsRegistry<UserSettings>,
    args: &[&str],
    bangs: usize,
) -> ParsedCommand {
    ParsedCommand::Write {
        path: path_arg(args),
        bangs,
    }
}

fn parse_write_quit(
    _registry: &SettingsRegistry<UserSettings>,
    args: &[&str],
    bangs: usize,
) -> ParsedCommand {
    ParsedCommand::WriteQuit {
        path: path_arg(args),
        bangs,
    }
}

fn parse_edit(
    _registry: &SettingsRegistry<UserSettings>,
    args: &[&str],
    bangs: usize,
) -> ParsedCommand {
    ParsedCommand::Edit {
        path: path_arg(args),
        bangs,
    }
}

fn parse_notify(
    _registry: &SettingsRegistry<UserSettings>,
    args: &[&str],
    bangs: usize,
) -> ParsedCommand {
    if args.len() == 1 && (args[0] == "clear" || args[0] == "clear!") {
        let extra_bangs = usize::from(args[0].ends_with('!'));
        return ParsedCommand::Notify {
            kind: "clear".to_string(),
            message: String::new(),
            bangs: bangs + extra_bangs,
        };
    }
    if args.len() < 2 {
        return ParsedCommand::Unknown {
            name: "notify (usage: :notify <type> <message>)".to_string(),
            args: vec![],
        };
    }

    let kind = args[0].to_string();
    let message = args[1..].join(" ");

    ParsedCommand::Notify {
        kind,
        message,
        bangs,
    }
}

fn parse_redraw(
    _registry: &SettingsRegistry<UserSettings>,
    args: &[&str],
    bangs: usize,
) -> ParsedCommand {
    if !args.is_empty() {
        return ParsedCommand::Unknown {
            name: "redraw (usage: :redraw)".to_string(),
            args: vec![],
        };
    }
    ParsedCommand::Redraw { bangs }
}

fn parse_reload(
    _registry: &SettingsRegistry<UserSettings>,
    args: &[&str],
    bangs: usize,
) -> ParsedCommand {
    if !args.is_empty() {
        return ParsedCommand::Unknown {
            name: "reload (usage: :reload)".to_string(),
            args: vec![],
        };
    }
    ParsedCommand::Reload { bangs }
}

const fn parse_bnext(
    _registry: &SettingsRegistry<UserSettings>,
    _args: &[&str],
    bangs: usize,
) -> ParsedCommand {
    ParsedCommand::BufferNext { bangs }
}

const fn parse_bprev(
    _registry: &SettingsRegistry<UserSettings>,
    _args: &[&str],
    bangs: usize,
) -> ParsedCommand {
    ParsedCommand::BufferPrevious { bangs }
}

const fn parse_blist(
    _registry: &SettingsRegistry<UserSettings>,
    _args: &[&str],
    _bangs: usize,
) -> ParsedCommand {
    ParsedCommand::BufferList
}

fn parse_buffer_root(
    _registry: &SettingsRegistry<UserSettings>,
    args: &[&str],
    bangs: usize,
) -> ParsedCommand {
    args.first()
        .map_or(ParsedCommand::OpenBufferList { bangs }, |arg| {
            match arg.parse::<usize>() {
                Ok(index) if index > 0 => ParsedCommand::BufferGoto { index, bangs },
                _ => ParsedCommand::Unknown {
                    name: format!("buffer {arg}"),
                    args: vec![],
                },
            }
        })
}

fn parse_bdelete(
    _registry: &SettingsRegistry<UserSettings>,
    args: &[&str],
    bangs: usize,
) -> ParsedCommand {
    args.first().map_or(
        ParsedCommand::BufferDelete { index: None, bangs },
        |arg| match arg.parse::<usize>() {
            Ok(index) if index > 0 => ParsedCommand::BufferDelete {
                index: Some(index),
                bangs,
            },
            _ => ParsedCommand::Unknown {
                name: format!("bdelete {arg}"),
                args: vec![],
            },
        },
    )
}

const fn parse_nohighlight(
    _registry: &SettingsRegistry<UserSettings>,
    _args: &[&str],
    bangs: usize,
) -> ParsedCommand {
    ParsedCommand::NoHighlight { bangs }
}

fn parse_undo(
    _registry: &SettingsRegistry<UserSettings>,
    args: &[&str],
    bangs: usize,
) -> ParsedCommand {
    if args.is_empty() {
        // Simple undo
        return ParsedCommand::Undo { count: None, bangs };
    }

    // Try to parse as sequence number (goto)
    if let Ok(seq) = args[0].parse::<u64>() {
        return ParsedCommand::UndoGoto { seq, bangs };
    }

    // Try to parse as count (for multiple undos)
    ParsedCommand::Unknown {
        name: format!("undo (invalid argument: {})", args[0]),
        args: vec![],
    }
}

fn parse_redo(
    _registry: &SettingsRegistry<UserSettings>,
    args: &[&str],
    bangs: usize,
) -> ParsedCommand {
    if args.is_empty() {
        // Simple redo
        return ParsedCommand::Redo { count: None, bangs };
    }

    // Try to parse as count
    if let Ok(count) = args[0].parse::<u64>() {
        return ParsedCommand::Redo {
            count: Some(count),
            bangs,
        };
    }

    ParsedCommand::Unknown {
        name: format!("redo (invalid argument: {})", args[0]),
        args: vec![],
    }
}

const fn parse_checkpoint(
    _registry: &SettingsRegistry<UserSettings>,
    _args: &[&str],
    bangs: usize,
) -> ParsedCommand {
    ParsedCommand::Checkpoint { bangs }
}

fn parse_substitute_impl(
    _registry: &SettingsRegistry<UserSettings>,
    args: &[&str],
    bangs: usize,
    range: Option<String>,
) -> ParsedCommand {
    let raw_args = args.join(" ");
    let raw_args = raw_args.trim();

    if raw_args.is_empty() {
        return ParsedCommand::Unknown {
            name: "substitute (usage: :s/pattern/replacement/flags)".to_string(),
            args: vec![],
        };
    }

    // 1. Get separator
    let separator = raw_args.chars().next().unwrap();
    let mut chars = raw_args.chars().skip(1); // Skip separator

    // 2. Parse pattern
    let mut pattern = String::new();
    let mut escaped = false;
    for c in chars.by_ref() {
        if escaped {
            pattern.push(c);
            escaped = false;
        } else if c == '\\' {
            pattern.push(c);
            escaped = true;
        } else if c == separator {
            break;
        } else {
            pattern.push(c);
        }
    }
    // 3. Parse replacement
    let mut replacement = String::new();
    escaped = false;
    let mut found_sep = false;
    // chars iterator continues from after first separator
    for c in chars.by_ref() {
        if escaped {
            replacement.push(c);
            escaped = false;
        } else if c == '\\' {
            replacement.push(c);
            escaped = true;
        } else if c == separator {
            found_sep = true;
            break;
        } else {
            replacement.push(c);
        }
    }

    // 4. Parse flags
    let flags_str: String = if found_sep {
        // Rest determines flags
        chars.collect()
    } else {
        String::new()
    };

    // 5. Separate flags
    let mut subst_flags = String::new();
    let mut regex_flags = String::new();

    for c in flags_str.chars() {
        if c == 'g' {
            subst_flags.push(c);
        } else {
            regex_flags.push(c);
        }
    }

    // append regex flags to pattern if present
    if !regex_flags.is_empty() {
        pattern.push_str(" /");
        pattern.push('/');
        pattern.push_str(&regex_flags);
    }

    ParsedCommand::Substitute {
        pattern,
        replacement,
        flags: subst_flags,
        range,
        bangs,
    }
}

fn parse_substitute(
    registry: &SettingsRegistry<UserSettings>,
    args: &[&str],
    bangs: usize,
) -> ParsedCommand {
    parse_substitute_impl(registry, args, bangs, None)
}

fn parse_substitute_range(
    registry: &SettingsRegistry<UserSettings>,
    args: &[&str],
    bangs: usize,
) -> ParsedCommand {
    parse_substitute_impl(registry, args, bangs, Some("%".to_string()))
}

const fn set_command(
    local: bool,
    option: String,
    value: Option<String>,
    bangs: usize,
) -> ParsedCommand {
    if local {
        ParsedCommand::SetLocal {
            option,
            value,
            bangs,
        }
    } else {
        ParsedCommand::Set {
            option,
            value,
            bangs,
        }
    }
}

// Set command logic
fn parse_set_impl(
    registry: &SettingsRegistry<UserSettings>,
    args: &[&str],
    bangs: usize,
    local: bool,
) -> ParsedCommand {
    if args.is_empty() {
        return ParsedCommand::Unknown {
            name: "set".to_string(),
            args: vec![],
        };
    }

    let option_str = args[0];
    let resolver = SettingsResolver::new(
        crate::document::definitions::create_document_settings_registry(),
        *registry,
    );
    let match_option = |name: &str| resolver.match_name(name, local).0;

    // Check for "no" prefix (boolean off) - case insensitive
    let option_lower = option_str.to_lowercase();
    if let Some(option_without_no) = option_lower
        .strip_prefix("no")
        .filter(|rest| !rest.is_empty())
    {
        match match_option(option_without_no) {
            MatchResult::Exact(name) | MatchResult::Prefix(name) => {
                return set_command(local, name, Some("false".to_string()), bangs);
            }
            MatchResult::Ambiguous { prefix, matches } => {
                return ParsedCommand::Ambiguous {
                    prefix: format!("no{prefix}"),
                    matches: matches.iter().map(|m| format!("no{m}")).collect(),
                };
            }
            MatchResult::Unknown(_) => {
                // Fall through to try as regular option
            }
        }
    }

    // Check for assignment syntax: option=value
    if let Some((option_part, value)) = option_str.split_once('=') {
        let value = value.to_string();

        match match_option(option_part) {
            MatchResult::Exact(name) | MatchResult::Prefix(name) => {
                return set_command(local, name, Some(value), bangs);
            }
            MatchResult::Ambiguous { prefix, matches } => {
                return ParsedCommand::Ambiguous {
                    prefix: format!("{prefix}="),
                    matches,
                };
            }
            MatchResult::Unknown(_) => {
                return set_command(local, option_part.to_string(), Some(value), bangs);
            }
        }
    }

    // Check for space-separated value
    if args.len() > 1 {
        let value = args[1].to_string();

        match match_option(option_str) {
            MatchResult::Exact(name) | MatchResult::Prefix(name) => {
                return set_command(local, name, Some(value), bangs);
            }
            MatchResult::Ambiguous { prefix, matches } => {
                return ParsedCommand::Ambiguous { prefix, matches };
            }
            MatchResult::Unknown(_) => {
                return set_command(local, option_str.to_string(), Some(value), bangs);
            }
        }
    }

    // Boolean on (no value specified)
    match match_option(option_str) {
        MatchResult::Exact(name) | MatchResult::Prefix(name) => {
            set_command(local, name, Some("true".to_string()), bangs)
        }
        MatchResult::Ambiguous { prefix, matches } => ParsedCommand::Ambiguous { prefix, matches },
        MatchResult::Unknown(_) => set_command(
            local,
            option_str.to_string(),
            Some("true".to_string()),
            bangs,
        ),
    }
}

fn parse_set(
    registry: &SettingsRegistry<UserSettings>,
    args: &[&str],
    bangs: usize,
) -> ParsedCommand {
    parse_set_impl(registry, args, bangs, false)
}

fn parse_setlocal(
    registry: &SettingsRegistry<UserSettings>,
    args: &[&str],
    bangs: usize,
) -> ParsedCommand {
    parse_set_impl(registry, args, bangs, true)
}

fn parse_file(
    _registry: &SettingsRegistry<UserSettings>,
    args: &[&str],
    bangs: usize,
) -> ParsedCommand {
    let path = if args.is_empty() {
        None
    } else {
        Some(args[0].to_string())
    };
    ParsedCommand::File { path, bangs }
}

const fn parse_undotree(
    _registry: &SettingsRegistry<UserSettings>,
    _args: &[&str],
    bangs: usize,
) -> ParsedCommand {
    ParsedCommand::UndoTree { bangs }
}

fn parse_messages(
    _registry: &SettingsRegistry<UserSettings>,
    args: &[&str],
    bangs: usize,
) -> ParsedCommand {
    let show_all = args.first().is_some_and(|a| *a == "all");
    ParsedCommand::Messages { show_all, bangs }
}

fn parse_registers(
    _registry: &SettingsRegistry<UserSettings>,
    args: &[&str],
    bangs: usize,
) -> ParsedCommand {
    let filter = args.concat();
    ParsedCommand::Registers {
        filter: (!filter.is_empty()).then_some(filter),
        bangs,
    }
}

const fn parse_clipboard(
    _registry: &SettingsRegistry<UserSettings>,
    _args: &[&str],
    bangs: usize,
) -> ParsedCommand {
    ParsedCommand::Clipboard { bangs }
}

fn parse_terminal(
    _registry: &SettingsRegistry<UserSettings>,
    args: &[&str],
    bangs: usize,
) -> ParsedCommand {
    let cmd = if args.is_empty() {
        None
    } else {
        Some(args.join(" "))
    };
    ParsedCommand::Terminal { cmd, bangs }
}

fn parse_git(
    _registry: &SettingsRegistry<UserSettings>,
    args: &[&str],
    bangs: usize,
) -> ParsedCommand {
    ParsedCommand::Git {
        args: args.join(" "),
        bangs,
    }
}

fn parse_split_base(args: &[&str], bangs: usize) -> (SplitSubcommand, usize) {
    let sub = match args.first() {
        None | Some(&".") => SplitSubcommand::Current,
        Some(path) => SplitSubcommand::File(path.to_string()),
    };
    (sub, bangs)
}

fn parse_split(
    _registry: &SettingsRegistry<UserSettings>,
    args: &[&str],
    bangs: usize,
) -> ParsedCommand {
    if let Some(s) = args.first() {
        if s.starts_with(':') {
            return ParsedCommand::Unknown {
                name: format!("unknown split subcommand '{s}'"),
                args: vec![],
            };
        }
    }
    let (subcommand, bangs) = parse_split_base(args, bangs);
    ParsedCommand::Split { subcommand, bangs }
}

fn parse_vsplit(
    _registry: &SettingsRegistry<UserSettings>,
    args: &[&str],
    bangs: usize,
) -> ParsedCommand {
    if let Some(s) = args.first() {
        if s.starts_with(':') {
            return ParsedCommand::Unknown {
                name: format!("unknown vsplit subcommand '{s}'"),
                args: vec![],
            };
        }
    }
    let (subcommand, bangs) = parse_split_base(args, bangs);
    ParsedCommand::VSplit { subcommand, bangs }
}

const fn split_cmd(sub: SplitSubcommand, bangs: usize) -> ParsedCommand {
    ParsedCommand::Split {
        subcommand: sub,
        bangs,
    }
}

const fn vsplit_cmd(sub: SplitSubcommand, bangs: usize) -> ParsedCommand {
    ParsedCommand::VSplit {
        subcommand: sub,
        bangs,
    }
}

const fn parse_split_left(
    _: &SettingsRegistry<UserSettings>,
    _: &[&str],
    b: usize,
) -> ParsedCommand {
    split_cmd(SplitSubcommand::Navigate(Direction::Left), b)
}
const fn parse_split_right(
    _: &SettingsRegistry<UserSettings>,
    _: &[&str],
    b: usize,
) -> ParsedCommand {
    split_cmd(SplitSubcommand::Navigate(Direction::Right), b)
}
const fn parse_split_up(_: &SettingsRegistry<UserSettings>, _: &[&str], b: usize) -> ParsedCommand {
    split_cmd(SplitSubcommand::Navigate(Direction::Up), b)
}
const fn parse_split_down(
    _: &SettingsRegistry<UserSettings>,
    _: &[&str],
    b: usize,
) -> ParsedCommand {
    split_cmd(SplitSubcommand::Navigate(Direction::Down), b)
}
fn parse_split_resize(
    _: &SettingsRegistry<UserSettings>,
    args: &[&str],
    bangs: usize,
) -> ParsedCommand {
    split_cmd(
        SplitSubcommand::Resize(args.first().and_then(|s| s.parse().ok()).unwrap_or(1)),
        bangs,
    )
}

const fn parse_vsplit_left(
    _: &SettingsRegistry<UserSettings>,
    _: &[&str],
    b: usize,
) -> ParsedCommand {
    vsplit_cmd(SplitSubcommand::Navigate(Direction::Left), b)
}
const fn parse_vsplit_right(
    _: &SettingsRegistry<UserSettings>,
    _: &[&str],
    b: usize,
) -> ParsedCommand {
    vsplit_cmd(SplitSubcommand::Navigate(Direction::Right), b)
}
const fn parse_vsplit_up(
    _: &SettingsRegistry<UserSettings>,
    _: &[&str],
    b: usize,
) -> ParsedCommand {
    vsplit_cmd(SplitSubcommand::Navigate(Direction::Up), b)
}
const fn parse_vsplit_down(
    _: &SettingsRegistry<UserSettings>,
    _: &[&str],
    b: usize,
) -> ParsedCommand {
    vsplit_cmd(SplitSubcommand::Navigate(Direction::Down), b)
}
fn parse_vsplit_resize(
    _: &SettingsRegistry<UserSettings>,
    args: &[&str],
    bangs: usize,
) -> ParsedCommand {
    vsplit_cmd(
        SplitSubcommand::Resize(args.first().and_then(|s| s.parse().ok()).unwrap_or(1)),
        bangs,
    )
}

const fn parse_split_move_left(
    _: &SettingsRegistry<UserSettings>,
    _: &[&str],
    b: usize,
) -> ParsedCommand {
    split_cmd(SplitSubcommand::Move(Direction::Left), b)
}
const fn parse_split_move_right(
    _: &SettingsRegistry<UserSettings>,
    _: &[&str],
    b: usize,
) -> ParsedCommand {
    split_cmd(SplitSubcommand::Move(Direction::Right), b)
}
const fn parse_split_move_up(
    _: &SettingsRegistry<UserSettings>,
    _: &[&str],
    b: usize,
) -> ParsedCommand {
    split_cmd(SplitSubcommand::Move(Direction::Up), b)
}
const fn parse_split_move_down(
    _: &SettingsRegistry<UserSettings>,
    _: &[&str],
    b: usize,
) -> ParsedCommand {
    split_cmd(SplitSubcommand::Move(Direction::Down), b)
}
const fn parse_split_exchange(
    _: &SettingsRegistry<UserSettings>,
    _: &[&str],
    b: usize,
) -> ParsedCommand {
    split_cmd(SplitSubcommand::Exchange, b)
}
const fn parse_split_prev(
    _: &SettingsRegistry<UserSettings>,
    _: &[&str],
    b: usize,
) -> ParsedCommand {
    split_cmd(SplitSubcommand::PreviousWindow, b)
}
const fn parse_split_equalize(
    _: &SettingsRegistry<UserSettings>,
    _: &[&str],
    b: usize,
) -> ParsedCommand {
    split_cmd(SplitSubcommand::Equalize, b)
}

const fn parse_vsplit_move_left(
    _: &SettingsRegistry<UserSettings>,
    _: &[&str],
    b: usize,
) -> ParsedCommand {
    vsplit_cmd(SplitSubcommand::Move(Direction::Left), b)
}
const fn parse_vsplit_move_right(
    _: &SettingsRegistry<UserSettings>,
    _: &[&str],
    b: usize,
) -> ParsedCommand {
    vsplit_cmd(SplitSubcommand::Move(Direction::Right), b)
}
const fn parse_vsplit_move_up(
    _: &SettingsRegistry<UserSettings>,
    _: &[&str],
    b: usize,
) -> ParsedCommand {
    vsplit_cmd(SplitSubcommand::Move(Direction::Up), b)
}
const fn parse_vsplit_move_down(
    _: &SettingsRegistry<UserSettings>,
    _: &[&str],
    b: usize,
) -> ParsedCommand {
    vsplit_cmd(SplitSubcommand::Move(Direction::Down), b)
}
const fn parse_vsplit_exchange(
    _: &SettingsRegistry<UserSettings>,
    _: &[&str],
    b: usize,
) -> ParsedCommand {
    vsplit_cmd(SplitSubcommand::Exchange, b)
}
const fn parse_vsplit_prev(
    _: &SettingsRegistry<UserSettings>,
    _: &[&str],
    b: usize,
) -> ParsedCommand {
    vsplit_cmd(SplitSubcommand::PreviousWindow, b)
}

const SPLIT_SUB_DESC: &[CommandDescriptor] = &[
    CommandDescriptor {
        name: "left",
        aliases: &["l"],
        description: "Navigate to left pane",
        factory: Some(parse_split_left),
        subcommands: &[],
        completion: CompletionHint::None,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "right",
        aliases: &["r"],
        description: "Navigate to right pane",
        factory: Some(parse_split_right),
        subcommands: &[],
        completion: CompletionHint::None,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "up",
        aliases: &["u"],
        description: "Navigate to pane above",
        factory: Some(parse_split_up),
        subcommands: &[],
        completion: CompletionHint::None,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "down",
        aliases: &["d"],
        description: "Navigate to pane below",
        factory: Some(parse_split_down),
        subcommands: &[],
        completion: CompletionHint::None,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "resize",
        aliases: &[],
        description: "Resize pane",
        factory: Some(parse_split_resize),
        subcommands: &[],
        completion: CompletionHint::None,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "move-left",
        aliases: &["H"],
        description: "Move window to the left",
        factory: Some(parse_split_move_left),
        subcommands: &[],
        completion: CompletionHint::None,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "move-right",
        aliases: &["L"],
        description: "Move window to the right",
        factory: Some(parse_split_move_right),
        subcommands: &[],
        completion: CompletionHint::None,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "move-up",
        aliases: &["K"],
        description: "Move window upward",
        factory: Some(parse_split_move_up),
        subcommands: &[],
        completion: CompletionHint::None,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "move-down",
        aliases: &["J"],
        description: "Move window downward",
        factory: Some(parse_split_move_down),
        subcommands: &[],
        completion: CompletionHint::None,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "exchange",
        aliases: &["x"],
        description: "Swap focused window with previous window",
        factory: Some(parse_split_exchange),
        subcommands: &[],
        completion: CompletionHint::None,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "prev",
        aliases: &["w"],
        description: "Focus previously focused window",
        factory: Some(parse_split_prev),
        subcommands: &[],
        completion: CompletionHint::None,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "equalize",
        aliases: &["=", "eq"],
        description: "Make all windows equal size",
        factory: Some(parse_split_equalize),
        subcommands: &[],
        completion: CompletionHint::None,
        subcommand_prefix: "",
    },
];

const VSPLIT_SUB_DESC: &[CommandDescriptor] = &[
    CommandDescriptor {
        name: "left",
        aliases: &["l"],
        description: "Navigate to left pane",
        factory: Some(parse_vsplit_left),
        subcommands: &[],
        completion: CompletionHint::None,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "right",
        aliases: &["r"],
        description: "Navigate to right pane",
        factory: Some(parse_vsplit_right),
        subcommands: &[],
        completion: CompletionHint::None,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "up",
        aliases: &["u"],
        description: "Navigate to pane above",
        factory: Some(parse_vsplit_up),
        subcommands: &[],
        completion: CompletionHint::None,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "down",
        aliases: &["d"],
        description: "Navigate to pane below",
        factory: Some(parse_vsplit_down),
        subcommands: &[],
        completion: CompletionHint::None,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "resize",
        aliases: &[],
        description: "Resize pane",
        factory: Some(parse_vsplit_resize),
        subcommands: &[],
        completion: CompletionHint::None,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "move-left",
        aliases: &["H"],
        description: "Move window to the left",
        factory: Some(parse_vsplit_move_left),
        subcommands: &[],
        completion: CompletionHint::None,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "move-right",
        aliases: &["L"],
        description: "Move window to the right",
        factory: Some(parse_vsplit_move_right),
        subcommands: &[],
        completion: CompletionHint::None,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "move-up",
        aliases: &["K"],
        description: "Move window upward",
        factory: Some(parse_vsplit_move_up),
        subcommands: &[],
        completion: CompletionHint::None,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "move-down",
        aliases: &["J"],
        description: "Move window downward",
        factory: Some(parse_vsplit_move_down),
        subcommands: &[],
        completion: CompletionHint::None,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "exchange",
        aliases: &["x"],
        description: "Swap focused window with previous window",
        factory: Some(parse_vsplit_exchange),
        subcommands: &[],
        completion: CompletionHint::None,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "prev",
        aliases: &["w"],
        description: "Focus previously focused window",
        factory: Some(parse_vsplit_prev),
        subcommands: &[],
        completion: CompletionHint::None,
        subcommand_prefix: "",
    },
];

const N: CompletionHint = CompletionHint::None;
const F: CompletionHint = CompletionHint::FilePath;
const D: CompletionHint = CompletionHint::Directory;
const S: CompletionHint = CompletionHint::Setting;
const L: CompletionHint = CompletionHint::LocalSetting;

const UNDO_SUBS: &[CommandDescriptor] = &[CommandDescriptor {
    name: "checkpoint",
    aliases: &[],
    description: "Create undo checkpoint",
    factory: Some(parse_checkpoint),
    subcommands: &[],
    completion: N,
    subcommand_prefix: "",
}];

const BUFFER_SUBS: &[CommandDescriptor] = &[
    CommandDescriptor {
        name: "next",
        aliases: &["n"],
        description: "Next buffer",
        factory: Some(parse_bnext),
        subcommands: &[],
        completion: N,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "previous",
        aliases: &["prev", "p"],
        description: "Previous buffer",
        factory: Some(parse_bprev),
        subcommands: &[],
        completion: N,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "list",
        aliases: &["ls", "l"],
        description: "List buffers",
        factory: Some(parse_blist),
        subcommands: &[],
        completion: N,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "delete",
        aliases: &["d", "bd"],
        description: "Delete buffer",
        factory: Some(parse_bdelete),
        subcommands: &[],
        completion: N,
        subcommand_prefix: "",
    },
];

fn parse_lsp(_: &SettingsRegistry<UserSettings>, _: &[&str], _: usize) -> ParsedCommand {
    ParsedCommand::InvalidArgument("Expected an LSP subcommand")
}

fn parse_lsp_definition(_: &SettingsRegistry<UserSettings>, _: &[&str], _: usize) -> ParsedCommand {
    ParsedCommand::Action(EditorAction::LspGotoDefinition)
}
fn parse_lsp_references(_: &SettingsRegistry<UserSettings>, _: &[&str], _: usize) -> ParsedCommand {
    ParsedCommand::Action(EditorAction::LspReferences)
}
fn parse_lsp_hover(_: &SettingsRegistry<UserSettings>, _: &[&str], _: usize) -> ParsedCommand {
    ParsedCommand::Action(EditorAction::LspHover)
}
fn parse_lsp_rename(_: &SettingsRegistry<UserSettings>, _: &[&str], _: usize) -> ParsedCommand {
    ParsedCommand::Action(EditorAction::LspRename)
}
fn parse_lsp_code_action(
    _: &SettingsRegistry<UserSettings>,
    _: &[&str],
    _: usize,
) -> ParsedCommand {
    ParsedCommand::Action(EditorAction::LspCodeAction)
}
fn parse_lsp_format(_: &SettingsRegistry<UserSettings>, _: &[&str], _: usize) -> ParsedCommand {
    ParsedCommand::Action(EditorAction::LspFormat)
}
fn parse_lsp_diagnostic(
    _: &SettingsRegistry<UserSettings>,
    args: &[&str],
    _: usize,
) -> ParsedCommand {
    match args {
        ["next"] => ParsedCommand::Action(EditorAction::LspDiagnosticNext),
        ["prev"] => ParsedCommand::Action(EditorAction::LspDiagnosticPrev),
        _ => ParsedCommand::InvalidArgument("Expected :lsp diagnostic next or prev"),
    }
}
fn parse_lsp_diagnostics_panel(
    _: &SettingsRegistry<UserSettings>,
    _: &[&str],
    _: usize,
) -> ParsedCommand {
    ParsedCommand::Action(EditorAction::LspDiagnosticsPanel)
}

const LSP_SUBS: &[CommandDescriptor] = &[
    CommandDescriptor {
        name: "definition",
        aliases: &["def"],
        description: "Go to definition",
        factory: Some(parse_lsp_definition),
        subcommands: &[],
        completion: N,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "references",
        aliases: &["ref"],
        description: "Show all references",
        factory: Some(parse_lsp_references),
        subcommands: &[],
        completion: N,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "hover",
        aliases: &["hov"],
        description: "Show hover documentation",
        factory: Some(parse_lsp_hover),
        subcommands: &[],
        completion: N,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "rename",
        aliases: &["rn"],
        description: "Open rename dialog",
        factory: Some(parse_lsp_rename),
        subcommands: &[],
        completion: N,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "code_action",
        aliases: &["ca"],
        description: "Show code actions",
        factory: Some(parse_lsp_code_action),
        subcommands: &[],
        completion: N,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "format",
        aliases: &["fmt"],
        description: "Format document",
        factory: Some(parse_lsp_format),
        subcommands: &[],
        completion: N,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "diagnostic",
        aliases: &["diag"],
        description: "Navigate diagnostics: diagnostic next / diagnostic prev",
        factory: Some(parse_lsp_diagnostic),
        subcommands: &[],
        completion: N,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "diagnostics_panel",
        aliases: &["dp"],
        description: "Open diagnostics panel",
        factory: Some(parse_lsp_diagnostics_panel),
        subcommands: &[],
        completion: N,
        subcommand_prefix: "",
    },
];

pub(super) const COMMANDS: &[CommandDescriptor] = &[
    // Core
    CommandDescriptor {
        name: "quit",
        aliases: &["q"],
        description: "Close the current buffer",
        factory: Some(parse_quit),
        subcommands: &[],
        completion: N,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "write",
        aliases: &["w"],
        description: "Save the current file",
        factory: Some(parse_write),
        subcommands: &[],
        completion: F,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "wq",
        aliases: &[],
        description: "Save the current file and quit",
        factory: Some(parse_write_quit),
        subcommands: &[],
        completion: F,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "edit",
        aliases: &["e"],
        description: "Edit a file",
        factory: Some(parse_edit),
        subcommands: &[],
        completion: F,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "set",
        aliases: &["se"],
        description: "Set an option",
        factory: Some(parse_set),
        subcommands: &[],
        completion: S,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "setlocal",
        aliases: &["setl"],
        description: "Set a local option",
        factory: Some(parse_setlocal),
        subcommands: &[],
        completion: L,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "notify",
        aliases: &[],
        description: "Show a notification",
        factory: Some(parse_notify),
        subcommands: &[],
        completion: N,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "redraw",
        aliases: &[],
        description: "Redraw the screen",
        factory: Some(parse_redraw),
        subcommands: &[],
        completion: N,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "reload",
        aliases: &[],
        description: "Reload the plugins",
        factory: Some(parse_reload),
        subcommands: &[],
        completion: N,
        subcommand_prefix: "",
    },
    // Buffer management
    CommandDescriptor {
        name: "buffer",
        aliases: &["b"],
        description: "Buffer management",
        factory: Some(parse_buffer_root),
        subcommands: BUFFER_SUBS,
        completion: N,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "bnext",
        aliases: &["bn"],
        description: "Next buffer",
        factory: Some(parse_bnext),
        subcommands: &[],
        completion: N,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "bprev",
        aliases: &["bp"],
        description: "Previous buffer",
        factory: Some(parse_bprev),
        subcommands: &[],
        completion: N,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "ls",
        aliases: &[],
        description: "List buffers",
        factory: Some(parse_blist),
        subcommands: &[],
        completion: N,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "bdelete",
        aliases: &["bd"],
        description: "Delete buffer",
        factory: Some(parse_bdelete),
        subcommands: &[],
        completion: N,
        subcommand_prefix: "",
    },
    // Search/replace
    CommandDescriptor {
        name: "nohighlight",
        aliases: &["noh"],
        description: "Clear search highlights",
        factory: Some(parse_nohighlight),
        subcommands: &[],
        completion: N,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "substitute",
        aliases: &["s"],
        description: "Search and replace text",
        factory: Some(parse_substitute),
        subcommands: &[],
        completion: N,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "substitute_range",
        aliases: &["s%"],
        description: "Search and replace text in whole file",
        factory: Some(parse_substitute_range),
        subcommands: &[],
        completion: N,
        subcommand_prefix: "",
    },
    // Undo/redo
    CommandDescriptor {
        name: "undo",
        aliases: &["u"],
        description: "Undo changes",
        factory: Some(parse_undo),
        subcommands: UNDO_SUBS,
        completion: N,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "redo",
        aliases: &["red"],
        description: "Redo changes",
        factory: Some(parse_redo),
        subcommands: UNDO_SUBS,
        completion: N,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "undotree",
        aliases: &["ut"],
        description: "Open undo tree visualization",
        factory: Some(parse_undotree),
        subcommands: &[],
        completion: N,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "messages",
        aliases: &["mes"],
        description: "Open messages log buffer",
        factory: Some(parse_messages),
        subcommands: &[],
        completion: N,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "clipboard",
        aliases: &["clip"],
        description: "Open clipboard ring index buffer",
        factory: Some(parse_clipboard),
        subcommands: &[],
        completion: N,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "registers",
        aliases: &["reg"],
        description: "Edit registers inline. Use :reg \" or :reg 0 for the latest yank or delete, and :reg + for the system clipboard. Without a filter, o and O create a named register below or above. Enter adds a line to a text value. On a mark, edit the line or column number or use dd to delete it. Use :w to save",
        factory: Some(parse_registers),
        subcommands: &[],
        completion: N,
        subcommand_prefix: "",
    },
    // LSP
    CommandDescriptor {
        name: "lsp",
        aliases: &[],
        description: "LSP actions",
        factory: Some(parse_lsp),
        subcommands: LSP_SUBS,
        completion: N,
        subcommand_prefix: "",
    },
    // File/window management
    CommandDescriptor {
        name: "file",
        aliases: &["f"],
        description: "Open file explorer",
        factory: Some(parse_file),
        subcommands: &[],
        completion: D,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "terminal",
        aliases: &["term"],
        description: "Open terminal buffer",
        factory: Some(parse_terminal),
        subcommands: &[],
        completion: F,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "git",
        aliases: &["Git", "G"],
        description: "Run a git subcommand and show its output",
        factory: Some(parse_git),
        subcommands: &[],
        completion: N,
        subcommand_prefix: "",
    },
    CommandDescriptor {
        name: "split",
        aliases: &["sp"],
        description: "Horizontal split",
        factory: Some(parse_split),
        subcommands: SPLIT_SUB_DESC,
        completion: F,
        subcommand_prefix: ":",
    },
    CommandDescriptor {
        name: "vsplit",
        aliases: &["vs"],
        description: "Vertical split",
        factory: Some(parse_vsplit),
        subcommands: VSPLIT_SUB_DESC,
        completion: F,
        subcommand_prefix: ":",
    },
];
