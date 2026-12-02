use super::{CursorCause, Edit, EditPolicy, EditSource};
use crate::buffer::TextBuffer;
use crate::document::Document;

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

    fn edit(&mut self, edit: Edit) -> bool {
        match self {
            Self::Document(doc) => matches!(doc.edit(edit, EditSource::Plugin), Ok(true)),
            Self::Snapshot(buffer, policy) => policy.project(buffer, edit),
        }
    }

    fn set_cursor(&mut self, cursor: usize) {
        match self {
            Self::Document(doc) => {
                let _ = doc.set_cursor(cursor, CursorCause::Plugin);
            }
            Self::Snapshot(buffer, _) => {
                let _ = buffer.set_cursor(cursor);
            }
        }
    }

    fn replace_all(&mut self, edits: &[TextEdit]) {
        match self {
            Self::Document(doc) => doc.edit_group("plugin edit", |doc| {
                for edit in edits {
                    let _ = doc.edit(
                        Edit::replace(edit.start..edit.end, edit.text.as_str()),
                        EditSource::Plugin,
                    );
                }
            }),
            Self::Snapshot(buffer, policy) => {
                for edit in edits {
                    policy.project(
                        buffer,
                        Edit::replace(edit.start..edit.end, edit.text.as_str()),
                    );
                }
            }
        }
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
                    if target.edit(Edit::replace(edit.start..edit.end, edit.text)) {
                        target.set_cursor(edit.cursor.min(target.buffer().len()));
                    }
                }
            }
            Self::ReplaceText(edits) => target.replace_all(edits),
            Self::Cursor { .. } => {}
        }
    }
}
