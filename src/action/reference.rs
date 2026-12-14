use super::table::{ACTIONS, KIND_ACTIONS};
use crate::reference_docs::{cell, code, Page};
use std::collections::BTreeMap;

const ARG_SHAPES: &[(&str, &str)] = &[
    ("text", "any string; the rest of the id after the `:`"),
    ("path", "a non-empty file system path"),
    ("count", "a non-negative integer"),
    ("int", "a signed integer"),
    ("char", "exactly one character"),
    (
        "motion",
        "an `editor:move:` id without the prefix, e.g. `word:next` or `find_char:x`",
    ),
    (
        "text_object",
        "`<i|a|I|A>[n|p]<nesting><object key>`, e.g. `i0w`; see [text_objects.md](text_objects.md)",
    ),
    ("split_direction", "`horizontal` or `vertical`"),
    (
        "split_subcommand",
        "`current`, `exchange`, `previous`, `equalize`, `file:<path>`, `navigate:<dir>`, `move:<dir>` or `resize:<int>`; `<dir>` is `left`, `right`, `up` or `down`",
    ),
];

pub(crate) fn markdown() -> String {
    let mut page = Page::new("Actions");
    page.para("Every built-in action id that `rift.map.set`, `rift.action.run` and action keys accept.");

    page.heading(2, "Arguments");
    page.para("An action that takes arguments appends each one after a `:`, in order: `terminal:scroll:-10`, `editor:goto:line:42`, `window:split:vertical:navigate:left`. From Lua, pass them in `args` instead:");
    page.para("```lua\nrift.map.set(\"n\", \"<C-e>\", \"terminal:scroll\", { args = { -10 } })\nrift.action.run(\"editor:goto:line\", { 42 })\n```");
    page.para("Some ids appear twice, once without arguments and once with them (`history:undo_count`, `annotation:activate`). Both forms are valid.");
    page.table(
        &["Shape", "Value"],
        ARG_SHAPES
            .iter()
            .map(|(shape, value)| vec![code(shape), cell(value)]),
    );

    let mut namespaces: BTreeMap<&str, Vec<_>> = BTreeMap::new();
    for spec in ACTIONS {
        let namespace = spec.id.split_once(':').map_or(spec.id, |(ns, _)| ns);
        namespaces.entry(namespace).or_default().push(spec);
    }
    for (namespace, specs) in namespaces {
        page.heading(2, &code(namespace));
        page.table(
            &["Action", "Arguments", "Description"],
            specs.into_iter().map(|spec| {
                let args = spec
                    .arg_names
                    .iter()
                    .zip(spec.args)
                    .map(|(name, shape)| format!("{}: {}", code(name), shape.name()))
                    .collect::<Vec<_>>()
                    .join(", ");
                vec![code(spec.id), args, cell(spec.doc)]
            }),
        );
    }

    page.heading(2, "Buffer-kind actions");
    page.para("These actions work only in a buffer of one kind. Map them with the `kind` option, e.g. `rift.map.set(\"n\", \"o\", \"explorer:select\", { kind = \"directory\" })`. None of them takes arguments.");
    for (kind, specs) in KIND_ACTIONS {
        page.heading(3, &code(kind));
        page.table(
            &["Action", "Description"],
            specs
                .iter()
                .map(|spec| vec![code(spec.id), cell(spec.doc)]),
        );
    }
    page.finish()
}
