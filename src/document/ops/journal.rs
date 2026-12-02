use super::super::Document;
#[cfg(feature = "plugins")]
use std::sync::Arc;

#[cfg(feature = "plugins")]
const MAX_RECORDED_CHANGES: usize = 1000;
#[cfg(feature = "plugins")]
const MAX_RECORDED_BYTES: usize = 64 * 1024;

#[cfg(feature = "plugins")]
thread_local! {
    static RECORDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static SOURCE: std::cell::RefCell<Option<Arc<str>>> = const { std::cell::RefCell::new(None) };
}

#[cfg(feature = "plugins")]
pub(crate) fn set_recording_text_changes(enabled: bool) {
    RECORDING.with(|flag| flag.set(enabled));
}

#[cfg(feature = "plugins")]
pub(in crate::document) fn recording_text_changes() -> bool {
    RECORDING.with(std::cell::Cell::get)
}

#[cfg(feature = "plugins")]
pub(crate) fn with_text_change_source<R>(source: Option<Arc<str>>, run: impl FnOnce() -> R) -> R {
    let previous = SOURCE.with(|slot| slot.replace(source));
    let result = run();
    SOURCE.with(|slot| slot.replace(previous));
    result
}

#[cfg(feature = "plugins")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TextChange {
    pub(crate) start: (usize, usize),
    pub(crate) old_stop: (usize, usize),
    pub(crate) new_stop: (usize, usize),
    pub(crate) old_text: Vec<u8>,
    pub(crate) new_text: Vec<u8>,
}

#[cfg(feature = "plugins")]
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct TextEdits {
    pub(crate) source: Option<Arc<str>>,
    pub(crate) changes: Vec<TextChange>,
    pub(crate) truncated: bool,
    bytes: usize,
}

#[cfg(any(feature = "plugins", feature = "lsp"))]
#[derive(Debug, Default)]
pub(crate) struct ChangeJournal {
    #[cfg(any(feature = "plugins", feature = "lsp"))]
    recorded: Changes,
    #[cfg(feature = "plugins")]
    cursor: bool,
    #[cfg(feature = "plugins")]
    reported_cursor: usize,
}

#[cfg(any(feature = "plugins", feature = "lsp"))]
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Changes {
    pub(crate) text: bool,
    #[cfg(feature = "plugins")]
    pub(crate) cursor: Option<(usize, usize)>,
    #[cfg(feature = "plugins")]
    pub(crate) selection: bool,
    #[cfg(feature = "plugins")]
    pub(crate) edits: TextEdits,
}

impl Document {
    pub(in crate::document) const fn record_text_change(&mut self) {
        #[cfg(any(feature = "plugins", feature = "lsp"))]
        {
            self.journal.recorded.text = true;
        }
        #[cfg(feature = "plugins")]
        {
            self.journal.cursor = true;
        }
    }

    pub(in crate::document) const fn record_cursor_change(&mut self) {
        #[cfg(feature = "plugins")]
        {
            self.journal.cursor = true;
        }
    }

    pub(in crate::document) const fn record_selection_change(&mut self) {
        #[cfg(feature = "plugins")]
        {
            self.journal.recorded.selection = true;
        }
    }

    #[cfg(feature = "plugins")]
    pub(in crate::document) fn record_text_edit(&mut self, change: TextChange) {
        let edits = &mut self.journal.recorded.edits;
        edits.source = SOURCE.with(|slot| slot.borrow().clone());
        if edits.truncated {
            return;
        }
        let size = change.old_text.len() + change.new_text.len();
        if edits.changes.len() >= MAX_RECORDED_CHANGES || edits.bytes + size > MAX_RECORDED_BYTES {
            edits.truncated = true;
            return;
        }
        edits.bytes += size;
        edits.changes.push(change);
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn drain_changes(&mut self) -> Changes {
        let cursor = self.buffer.cursor();
        let journal = std::mem::replace(
            &mut self.journal,
            ChangeJournal {
                reported_cursor: cursor,
                ..ChangeJournal::default()
            },
        );
        let moved = journal.cursor && cursor != journal.reported_cursor;
        let mut changes = Changes {
            cursor: moved.then(|| {
                let row = self.buffer.line_index.get_line_at(cursor);
                (row, cursor - self.buffer.line_index.get_line_start(row))
            }),
            ..journal.recorded
        };
        if changes.text && changes.edits.changes.is_empty() {
            changes.edits.truncated = true;
        }
        changes
    }

    #[cfg(all(feature = "lsp", not(feature = "plugins")))]
    pub(crate) fn drain_changes(&mut self) -> Changes {
        std::mem::take(&mut self.journal).recorded
    }
}
