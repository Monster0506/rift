use super::descriptor::{SettingDescriptor, SettingType};
use crate::document::definitions::{create_document_settings_registry, DocumentOptions};
use crate::reference_docs::{cell, code, code_list, Page};
use crate::state::definitions::create_settings_registry;
use crate::state::UserSettings;
use std::fmt::Display;

fn range<T: Display>(base: &str, min: Option<T>, max: Option<T>) -> String {
    match (min, max) {
        (Some(min), Some(max)) => format!("{base}, {min}–{max}"),
        (Some(min), None) => format!("{base}, at least {min}"),
        (None, Some(max)) => format!("{base}, at most {max}"),
        (None, None) => base.to_string(),
    }
}

fn type_text(ty: &SettingType) -> String {
    match ty {
        SettingType::Boolean => "boolean".to_string(),
        SettingType::Integer { min, max } => range("integer", *min, *max),
        // `{:?}` keeps the `.0` on whole numbers, so a bound reads as a fraction.
        SettingType::Float { min, max } => range(
            "number",
            min.map(|v| format!("{v:?}")),
            max.map(|v| format!("{v:?}")),
        ),
        SettingType::Enum { variants } => format!("one of {}", code_list(variants.iter().copied())),
        SettingType::IntegerOrKeyword { keywords, .. } => {
            let keywords = code_list(keywords.iter().copied());
            format!("integer, {keywords}, or an expression using {keywords}")
        }
        SettingType::Color => "color".to_string(),
        SettingType::Path => "path".to_string(),
        SettingType::Text => "text".to_string(),
    }
}

fn table<T>(page: &mut Page, descriptors: &[SettingDescriptor<T>], defaults: &T) {
    page.table(
        &["Option", "Aliases", "Type", "Default", "Description"],
        descriptors.iter().map(|desc| {
            let default = (desc.get)(defaults).to_display_string();
            let default = if default.is_empty() {
                "empty".to_string()
            } else {
                code(&default)
            };
            vec![
                code(desc.name),
                cell(&code_list(desc.aliases.iter().copied())),
                cell(&type_text(&desc.ty)),
                cell(&default),
                cell(desc.description),
            ]
        }),
    );
}

pub(crate) fn markdown() -> String {
    let mut page = Page::new("Options");
    page.para("The built-in options and their default values. Names, types and descriptions come from `src/state/definitions.rs` (global options) and `src/document/definitions.rs` (buffer-local options).");

    page.heading(2, "Setting options");
    page.table(
        &["Form", "Effect"],
        [
            ["`:set name=value` or `:set name value`", "Set an option"],
            ["`:set name`", "Turn a boolean option on"],
            ["`:set noname`", "Turn a boolean option off"],
            [
                "`:setlocal name=value`",
                "Set a buffer-local option for the current buffer",
            ],
        ]
        .map(|row| row.map(str::to_string).to_vec()),
    );
    page.para("An option can be named by its full name, an alias, or any prefix that matches only one option. Booleans accept `true`/`false`, `on`/`off`, `yes`/`no` and `1`/`0`. `:setlocal` accepts only buffer-local options.");
    page.para("From Lua, use `rift.opt.set(name, value, opts)` and `rift.opt.get(name, opts)`. `rift.opt.list()` returns every option with its type and default.");
    page.para("```lua\nrift.opt.set(\"tabwidth\", 2, { scope = \"buf\" })\nrift.opt.set(\"appearance.theme\", \"nordic\")\n```");
    page.para("A color is a name (`red`, `darkgrey`, `grey`, …), `#rrggbb` or `#rgb`, `rgb(r, g, b)`, an ANSI 256 index as `ansi256(n)` or a bare `n`, or `none` for the terminal default. Setting `appearance.theme` replaces `appearance.background`, `appearance.foreground` and `appearance.cursor_color`, and clears both selection colors. Set those options after the theme. The color defaults below are the values of the default theme.");

    page.heading(2, "Global options");
    table(
        &mut page,
        create_settings_registry().descriptors(),
        &UserSettings::new(),
    );

    page.heading(2, "Buffer-local options");
    page.para("Each buffer has its own value for these options. `wrap` overrides the global `editor.soft_wrap` and `editor.wrap_width` for its buffer. A file that is opened keeps its own `line_ending` and `bomb`; the defaults apply to new buffers.");
    table(
        &mut page,
        create_document_settings_registry().descriptors(),
        &DocumentOptions::default(),
    );
    page.finish()
}
