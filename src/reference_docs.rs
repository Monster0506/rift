//! The reference pages in `docs/`, rendered from the built-in tables.
//!
//! `reference_docs_are_current` fails when a page is out of date;
//! `RIFT_BLESS_DOCS=1 cargo test reference_docs` rewrites the pages.

use std::path::Path;

/// A Markdown page built block by block; every block ends with a blank line.
pub(crate) struct Page(String);

impl Page {
    pub(crate) fn new(title: &str) -> Self {
        Self(format!("# {title}\n\n"))
    }

    pub(crate) fn heading(&mut self, level: usize, text: &str) {
        self.0.push_str(&"#".repeat(level));
        self.0.push(' ');
        self.0.push_str(text);
        self.0.push_str("\n\n");
    }

    pub(crate) fn para(&mut self, text: &str) {
        self.0.push_str(text);
        self.0.push_str("\n\n");
    }

    /// A table whose first column is left-aligned with `:--` and the rest with `:---`.
    /// Cells are written as given; wrap them with [`cell`] when they may hold a `|`.
    pub(crate) fn table(&mut self, header: &[&str], rows: impl IntoIterator<Item = Vec<String>>) {
        self.row(header.iter().copied());
        self.row((0..header.len()).map(|i| if i == 0 { ":--" } else { ":---" }));
        for row in rows {
            self.row(row.iter().map(String::as_str));
        }
        self.0.push('\n');
    }

    fn row<'a>(&mut self, cells: impl Iterator<Item = &'a str>) {
        self.0.push('|');
        for cell in cells {
            self.0.push(' ');
            self.0.push_str(cell);
            self.0.push_str(" |");
        }
        self.0.push('\n');
    }

    pub(crate) fn finish(self) -> String {
        let mut text = self.0;
        text.truncate(text.trim_end().len());
        text.push('\n');
        text
    }
}

/// Inline code, with a wider fence when the text holds a backtick.
pub(crate) fn code(text: &str) -> String {
    if text.contains('`') {
        format!("`` {text} ``")
    } else {
        format!("`{text}`")
    }
}

/// Table cell text: a `|` would end the cell.
pub(crate) fn cell(text: &str) -> String {
    text.replace('|', "\\|")
}

/// Inline code for each item, joined with `, `.
pub(crate) fn code_list<'a>(items: impl IntoIterator<Item = &'a str>) -> String {
    items.into_iter().map(code).collect::<Vec<_>>().join(", ")
}

#[test]
fn reference_docs_are_current() {
    let pages = [
        ("actions.md", crate::action::reference::markdown()),
        ("keys.md", crate::keymap::reference::markdown()),
        (
            "commands.md",
            crate::command_line::commands::reference::markdown(),
        ),
        (
            "options.md",
            crate::command_line::settings::reference::markdown(),
        ),
    ];
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs");
    let bless = std::env::var_os("RIFT_BLESS_DOCS").is_some();
    let mut stale = Vec::new();
    for (name, text) in pages {
        let path = dir.join(name);
        if std::fs::read_to_string(&path).ok().as_deref() == Some(text.as_str()) {
            continue;
        }
        if bless {
            std::fs::write(&path, text).expect("write reference page");
        } else {
            stale.push(name);
        }
    }
    assert!(
        stale.is_empty(),
        "docs/ pages out of date: {stale:?}; run `RIFT_BLESS_DOCS=1 cargo test reference_docs` to regenerate them"
    );
}
