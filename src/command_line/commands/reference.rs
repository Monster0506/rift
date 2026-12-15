use super::definitions::{CommandDescriptor, CompletionHint, COMMANDS};
use crate::reference_docs::{cell, code, code_list, Page};

const fn completes(hint: CompletionHint) -> &'static str {
    match hint {
        CompletionHint::None => "",
        CompletionHint::FilePath => "file",
        CompletionHint::Directory => "directory",
        CompletionHint::Setting => "option",
        CompletionHint::LocalSetting => "buffer-local option",
    }
}

/// What a subcommand table shows, to group commands that share one.
fn subcommand_rows(command: &CommandDescriptor) -> Vec<Vec<String>> {
    let prefix = command.subcommand_prefix;
    command
        .subcommands
        .iter()
        .map(|sub| {
            let aliases = sub
                .aliases
                .iter()
                .map(|alias| code(&format!("{prefix}{alias}")))
                .collect::<Vec<_>>()
                .join(", ");
            vec![
                code(&format!("{prefix}{}", sub.name)),
                cell(&aliases),
                cell(sub.description),
            ]
        })
        .collect()
}

pub(crate) fn markdown() -> String {
    let mut page = Page::new("Commands");
    page.para("The built-in Ex commands, from `src/command_line/commands/definitions.rs`. Type them after `:` in Normal mode, or run them from Lua with `rift.cmd.run(\"write\")`. Commands registered by plugins with `rift.cmd.register` are not listed here.");
    page.para("A command can be typed by its full name, by an alias, or by any prefix that matches only one command.");
    page.table(
        &["Command", "Aliases", "Completes", "Description"],
        COMMANDS.iter().map(|command| {
            vec![
                code(&format!(":{}", command.name)),
                cell(&code_list(command.aliases.iter().copied())),
                completes(command.completion).to_string(),
                cell(command.description),
            ]
        }),
    );

    page.heading(2, "Subcommands");
    page.para("Some commands take a subcommand as their first argument. `:buffer`, `:undo`, `:redo` and `:lsp` take it as a plain word, `:buffer next` or `:lsp format`. `:split` and `:vsplit` take it with a `:` in front, `:split :left` or `:vsplit :resize 5`. Without a subcommand, `:split` and `:vsplit` open a split, on the file argument when one is given.");
    let mut shown: Vec<Vec<Vec<String>>> = Vec::new();
    for command in COMMANDS.iter().filter(|c| !c.subcommands.is_empty()) {
        let rows = subcommand_rows(command);
        if shown.contains(&rows) {
            continue;
        }
        let sharing: Vec<String> = COMMANDS
            .iter()
            .filter(|other| subcommand_rows(other) == rows)
            .map(|other| code(&format!(":{}", other.name)))
            .collect();
        page.heading(3, &sharing.join(", "));
        page.table(&["Subcommand", "Aliases", "Description"], rows.clone());
        shown.push(rows);
    }
    page.para(
        "`:lsp diagnostic` takes one more word: `:lsp diagnostic next` or `:lsp diagnostic prev`.",
    );
    page.finish()
}
