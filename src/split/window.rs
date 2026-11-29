use crate::document::DocumentId;
use crate::viewport::Viewport;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct WindowId(u64);

impl WindowId {
    #[must_use]
    pub(crate) const fn new(id: u64) -> Self {
        Self(id)
    }

    #[must_use]
    #[cfg(feature = "plugins")]
    pub(crate) const fn get(self) -> u64 {
        self.0
    }

    pub(crate) const fn next(self) -> Self {
        Self(self.0 + 1)
    }
}

impl std::fmt::Display for WindowId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub(crate) struct WindowOptions {
    pub(crate) number: Option<bool>,
    pub(crate) wrap: Option<crate::document::definitions::WrapMode>,
}

pub(crate) struct Window {
    pub(crate) document_id: DocumentId,
    pub(crate) viewport: Viewport,
    pub(crate) options: WindowOptions,
    pub(super) saved_cursor: Option<usize>,
}

impl Window {
    #[must_use]
    pub(crate) fn new(document_id: DocumentId, rows: usize, cols: usize) -> Self {
        Self {
            document_id,
            viewport: Viewport::new(rows, cols),
            options: WindowOptions::default(),
            saved_cursor: None,
        }
    }

    #[must_use]
    pub(crate) fn shows_numbers(&self, doc: &crate::document::Document) -> bool {
        self.options
            .number
            .unwrap_or_else(|| doc.options().show_line_numbers())
    }

    pub(in crate::editor) fn view_cursor(&self, buffer: &crate::buffer::TextBuffer) -> usize {
        self.saved_cursor
            .map_or_else(|| buffer.cursor(), |position| position.min(buffer.len()))
    }
}
