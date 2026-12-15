use super::defaults::DEFAULT_BINDINGS;
use super::{KeyContext, MODES};
use crate::document::runtime::BufferKindRegistry;
use crate::reference_docs::{cell, code, Page};

const HEADER: &[&str] = &["Keys", "Action", "Description"];

fn rows(context: KeyContext) -> Vec<Vec<String>> {
    DEFAULT_BINDINGS
        .iter()
        .filter(|(contexts, ..)| contexts.contains(&context))
        .map(|&(_, keys, action, desc)| {
            vec![
                cell(&code(keys)),
                cell(&code(&action.escape_default().to_string())),
                cell(desc),
            ]
        })
        .collect()
}

const fn title(context: KeyContext) -> &'static str {
    match context {
        KeyContext::Global => "Global",
        KeyContext::Normal => "Normal",
        KeyContext::OperatorPending => "Operator-pending",
        KeyContext::Insert => "Insert",
        KeyContext::Command => "Command",
        KeyContext::Search => "Search",
        KeyContext::Terminal => "Terminal",
        KeyContext::TerminalNormal => "Terminal Normal",
        KeyContext::Visual => "Visual",
        KeyContext::Buffer(_) => "Buffer",
    }
}

pub(crate) fn markdown() -> String {
    let mut page = Page::new("Default Keys");
    page.para("The key bindings rift registers at startup, from `src/keymap/defaults.rs`. Each action is described in [actions.md](actions.md). At runtime, `rift.map.list(mode)` returns these bindings with `owner = \"default\"`, plus your own mappings.");
    page.para("Keys use rift key notation: `<C-x>` is Ctrl+x, `<S-x>` Shift, `<A-x>` Alt, `<lt>` a literal `<`. A sequence such as `gd` or `<C-w>h` is typed key by key.");
    page.para("To replace a binding, map the same keys in the same mode, e.g. `rift.map.set(\"t\", \"<C-\\\\>\", \"terminal:exit\")`. To bind a buffer-kind key, pass the kind: `rift.map.set(\"n\", \"o\", \"explorer:select\", { kind = \"directory\" })`.");

    page.heading(2, "Modes");
    page.para("Bindings listed under both Normal and Operator-pending also work as motions after an operator such as `d` or `c`. Each heading shows the mode name that `rift.map.set` accepts.");
    for &(short, _, context) in MODES {
        let rows = rows(context);
        if rows.is_empty() {
            continue;
        }
        page.heading(3, &format!("{} ({})", title(context), code(short)));
        page.table(HEADER, rows);
    }

    page.heading(2, "Buffer kinds");
    page.para(
        "These bindings apply only in a buffer of the named kind, on top of the mode bindings.",
    );
    let registry = BufferKindRegistry::with_builtins();
    let mut kinds = Vec::new();
    for &(contexts, ..) in DEFAULT_BINDINGS {
        for &context in contexts {
            if let KeyContext::Buffer(kind) = context {
                if !kinds.contains(&kind) {
                    kinds.push(kind);
                }
            }
        }
    }
    for kind in kinds {
        let descriptor = registry
            .get_by_id(kind)
            .expect("default bindings name built-in buffer kinds");
        page.heading(3, &code(descriptor.name()));
        page.table(HEADER, rows(KeyContext::Buffer(kind)));
    }
    page.finish()
}
