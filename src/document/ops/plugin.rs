use super::{CursorCause, Edit, EditPolicy, EditSource};
use crate::buffer::TextBuffer;
use crate::document::Document;
use std::ops::Range;

#[derive(Debug)]
pub(crate) struct TextEdit {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) text: String,
}

pub(crate) enum BufferChange<'a> {
    ReplaceLines {
        start: usize,
        end: usize,
        lines: &'a [String],
    },
    Cursor {
        row: usize,
        col: usize,
    },
    ReplaceText(&'a [TextEdit]),
}

pub(crate) enum BufferTarget<'a> {
    Document(&'a mut Document),
    Snapshot(&'a mut TextBuffer, EditPolicy),
}

impl BufferTarget<'_> {
    fn buffer(&self) -> &TextBuffer {
        match self {
            Self::Document(doc) => doc.buffer(),
            Self::Snapshot(buffer, _) => buffer,
        }
    }

    fn set_cursor(&mut self, position: usize) {
        match self {
            Self::Document(doc) => {
                let _ = doc.set_cursor(position, CursorCause::Plugin);
            }
            Self::Snapshot(buffer, _) => {
                let _ = buffer.set_cursor(position);
            }
        }
    }
}

enum BufferWriteTarget<'a> {
    Document(super::DocumentWrite<'a>),
    Snapshot(&'a mut TextBuffer, EditPolicy),
}

impl BufferWriteTarget<'_> {
    fn buffer(&self) -> &TextBuffer {
        match self {
            Self::Document(doc) => doc.buffer(),
            Self::Snapshot(buffer, _) => buffer,
        }
    }

    fn replace(&mut self, range: Range<usize>, text: &str) {
        match self {
            Self::Document(doc) => replace_in_document(doc, range, text),
            Self::Snapshot(buffer, policy) => replace_in_snapshot(buffer, *policy, range, text),
        }
    }

    fn replace_all(&mut self, edits: &[TextEdit]) {
        match self {
            Self::Document(doc) => doc.edit_group("plugin edit", |doc| {
                for edit in edits {
                    replace_in_document(doc, edit.start..edit.end, &edit.text);
                }
            }),
            Self::Snapshot(buffer, policy) => {
                for edit in edits {
                    replace_in_snapshot(buffer, *policy, edit.start..edit.end, &edit.text);
                }
            }
        }
    }
}

fn replace_in_document(doc: &mut super::DocumentWrite<'_>, range: Range<usize>, text: &str) {
    let cursor = shifted_cursor(doc.buffer().cursor(), &range, text);
    if matches!(
        doc.edit(Edit::replace(range, text), EditSource::Plugin),
        Ok(true)
    ) {
        let _ = doc.set_cursor(cursor.min(doc.buffer().len()), CursorCause::Plugin);
    }
}

fn replace_in_snapshot(
    buffer: &mut TextBuffer,
    policy: EditPolicy,
    range: Range<usize>,
    text: &str,
) {
    let cursor = shifted_cursor(buffer.cursor(), &range, text);
    if policy.project(buffer, Edit::replace(range, text)) {
        let _ = buffer.set_cursor(cursor.min(buffer.len()));
    }
}

fn shifted_cursor(cursor: usize, range: &Range<usize>, text: &str) -> usize {
    let inserted = text.chars().count();
    if cursor > range.end || (cursor == range.end && !range.is_empty()) {
        cursor - range.len() + inserted
    } else if cursor > range.start {
        let room = inserted - usize::from(text.ends_with('\n'));
        range.start + (cursor - range.start).min(room)
    } else {
        cursor
    }
}

impl BufferChange<'_> {
    pub(crate) fn apply(self, mut target: BufferTarget<'_>) {
        if let Self::Cursor { row, col } = self {
            target.set_cursor(target.buffer().line_col_position(row, col));
            return;
        }
        let mut writer = match target {
            BufferTarget::Document(doc) => {
                let Ok(write) = doc.write() else { return };
                BufferWriteTarget::Document(write)
            }
            BufferTarget::Snapshot(buffer, policy) if policy.check().is_ok() => {
                BufferWriteTarget::Snapshot(buffer, policy)
            }
            BufferTarget::Snapshot(..) => return,
        };
        self.apply_edit(&mut writer);
    }

    fn apply_edit(self, target: &mut BufferWriteTarget<'_>) {
        match self {
            Self::ReplaceLines { start, end, lines } => {
                if let Some(edit) = target.buffer().line_replacement(start, end, lines) {
                    target.replace(edit.start..edit.end, &edit.text);
                }
            }
            Self::ReplaceText(edits) => target.replace_all(edits),
            Self::Cursor { .. } => {}
        }
    }
}
