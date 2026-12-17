use super::rope::{LineStarts, PieceTable};
use crate::character::Character;

#[derive(Clone)]
pub struct LineIndex {
    pub(crate) table: PieceTable,
}

impl LineIndex {
    #[must_use]
    pub(super) fn new() -> Self {
        Self {
            table: PieceTable::new(Vec::new()),
        }
    }

    #[must_use]
    pub const fn from_table(table: PieceTable) -> Self {
        Self { table }
    }

    pub(crate) fn line_count(&self) -> usize {
        self.table.get_line_count()
    }

    #[must_use]
    pub fn get_start(&self, line_idx: usize) -> Option<usize> {
        (line_idx < self.table.get_line_count()).then(|| self.table.line_start_offset(line_idx))
    }

    pub(crate) fn get_line_start(&self, line_idx: usize) -> usize {
        self.table.line_start_offset(line_idx)
    }

    pub(crate) fn get_end(&self, line_idx: usize, total_len: usize) -> Option<usize> {
        if line_idx >= self.table.get_line_count() {
            return None;
        }

        if line_idx + 1 == self.table.get_line_count() {
            return Some(total_len);
        }

        let next_start = self.get_line_start(line_idx + 1);
        Some(next_start.saturating_sub(1))
    }

    #[must_use]
    pub fn get_line_at(&self, pos: usize) -> usize {
        self.table.line_at_char(pos)
    }

    pub(crate) fn line_starts(&self, first_line: usize) -> LineStarts<'_> {
        self.table.line_starts(first_line)
    }

    pub(super) fn insert(&mut self, pos: usize, chars: &[Character]) {
        self.table.insert(pos, chars);
    }

    pub(super) fn delete(&mut self, pos: usize, len: usize) {
        self.table.delete(pos..pos + len);
    }

    pub(super) fn replace(&mut self, pos: usize, count: usize, chars: &[Character]) {
        self.table.replace(pos, count, chars);
    }

    pub(super) fn len(&self) -> usize {
        self.table.len()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.table.is_empty()
    }

    pub(super) fn char_at(&self, pos: usize) -> Character {
        self.table.char_at(pos)
    }

    pub(super) fn byte_to_char(&self, byte_offset: usize) -> usize {
        self.table.byte_to_char(byte_offset)
    }

    pub(super) fn char_to_byte(&self, char_index: usize) -> usize {
        self.table.char_to_byte(char_index)
    }

    pub(super) fn bytes_range(&self, range: std::ops::Range<usize>) -> Vec<u8> {
        self.table.bytes_range(range)
    }

    #[cfg(any(debug_assertions, test))]
    pub(super) fn check_invariants(&self) -> Vec<String> {
        self.table.check_newline_invariants()
    }
}

impl Default for LineIndex {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for LineIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LineIndex")
            .field("lines", &self.line_count())
            .finish()
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
