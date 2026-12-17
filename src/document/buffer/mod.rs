use crate::buffer::api::BufferView;
use crate::character::Character;
use crate::error::RiftError;
use std::fmt::{self, Display};

use std::cell::RefCell;

pub(crate) mod api;
mod line_cache;
mod line_edit;
pub(crate) mod line_index;
mod movement;
pub(crate) mod rope;
#[cfg(test)]
mod word_motion_tests;
use line_cache::LineCache;
use line_index::LineIndex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CharEdit {
    pub(crate) pos: usize,
    pub(crate) del: usize,
    pub(crate) ins: usize,
}

const CHAR_EDIT_LOG_CAP: usize = 64;

#[cfg(test)]
pub(crate) fn decode_bytes(bytes: &[u8]) -> Vec<Character> {
    let mut chars = Vec::with_capacity(bytes.len());
    let mut remaining = bytes;
    loop {
        match std::str::from_utf8(remaining) {
            Ok(s) => {
                chars.extend(s.chars().map(Character::from));
                return chars;
            }
            Err(e) => {
                let valid_up_to = e.valid_up_to();
                // SAFETY: `valid_up_to` is the length of the prefix `from_utf8` validated.
                let valid = unsafe { std::str::from_utf8_unchecked(&remaining[..valid_up_to]) };
                chars.extend(valid.chars().map(Character::from));
                let error_len = e.error_len().unwrap_or(1);
                chars.extend(
                    remaining[valid_up_to..valid_up_to + error_len]
                        .iter()
                        .map(|&b| Character::Byte(b)),
                );
                remaining = &remaining[valid_up_to + error_len..];
            }
        }
    }
}

pub struct TextBuffer {
    pub line_index: LineIndex,
    cursor: usize,
    desired_col: Option<usize>,
    pub(in crate::document) revision: u64,
    line_cache: RefCell<LineCache>,
    char_edit_log: Vec<CharEdit>,
}

impl Clone for TextBuffer {
    fn clone(&self) -> Self {
        Self {
            line_index: self.line_index.clone(),
            cursor: self.cursor,
            desired_col: self.desired_col,
            revision: self.revision,
            line_cache: self.line_cache.clone(),
            char_edit_log: Vec::new(),
        }
    }
}

impl Default for TextBuffer {
    fn default() -> Self {
        Self {
            line_index: LineIndex::new(),
            cursor: 0,
            desired_col: None,
            revision: 0,
            line_cache: RefCell::new(LineCache::new()),
            char_edit_log: Vec::new(),
        }
    }
}

impl TextBuffer {
    /// # Errors
    /// Never returns `Err`.
    pub fn new(_initial_capacity: usize) -> Result<Self, RiftError> {
        Ok(Self::default())
    }

    #[must_use]
    pub(crate) fn from_chars(chars: &[Character]) -> Self {
        let mut buffer = Self::default();
        if !chars.is_empty() {
            buffer.insert_chars(chars);
        }
        buffer.cursor = 0;
        buffer
    }

    #[must_use]
    pub(crate) fn from_text(text: &str) -> Self {
        Self::from_chars(&text.chars().map(Character::from).collect::<Vec<_>>())
    }

    #[must_use]
    pub(crate) fn from_line_index(line_index: LineIndex) -> Self {
        Self {
            line_index,
            ..Self::default()
        }
    }

    fn log_char_edit(&mut self, pos: usize, del: usize, ins: usize) {
        if self.char_edit_log.len() < CHAR_EDIT_LOG_CAP {
            self.char_edit_log.push(CharEdit { pos, del, ins });
        }
    }

    pub(in crate::document) fn take_char_edits(&mut self) -> Vec<CharEdit> {
        std::mem::take(&mut self.char_edit_log)
    }

    #[must_use]
    pub(crate) const fn cursor(&self) -> usize {
        self.cursor
    }

    #[must_use]
    pub(crate) const fn revision(&self) -> u64 {
        self.revision
    }

    pub(in crate::document) fn set_cursor(&mut self, pos: usize) -> Result<(), RiftError> {
        let len = self.len();
        if pos > len {
            return Err(RiftError::new(
                crate::error::ErrorType::Internal,
                crate::constants::error_types::INVALID_CURSOR,
                format!("Cursor position {pos} out of bounds (len: {len})"),
            ));
        }

        self.cursor = pos;
        Ok(())
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.line_index.len()
    }

    #[must_use]
    pub(crate) fn byte_len(&self) -> usize {
        self.line_index.table.byte_len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.line_index.is_empty()
    }

    fn col_on_line(&self, line: usize) -> usize {
        let line_start = self.line_index.get_start(line).unwrap_or(0);
        self.cursor.saturating_sub(line_start)
    }

    pub(crate) fn get_col(&self) -> usize {
        self.col_on_line(self.get_line())
    }

    pub(crate) fn line_last_char(&self) -> usize {
        let line = self.get_line();
        let start = self.line_index.get_line_start(line);
        let end = self.line_index.get_end(line, self.len()).unwrap_or(start);
        end.saturating_sub(1).max(start)
    }

    #[cfg(test)]
    const fn desired_col(&self) -> Option<usize> {
        self.desired_col
    }

    pub(in crate::document) fn latch_desired_col(&mut self, col: usize) -> usize {
        *self.desired_col.get_or_insert(col)
    }

    pub(in crate::document) const fn clear_desired_col(&mut self) {
        self.desired_col = None;
    }

    fn char_pos_for_col(&self, line: usize, col: usize) -> usize {
        let line_start = self.line_index.get_start(line).unwrap_or(0);
        let line_end = self
            .line_index
            .get_end(line, self.len())
            .unwrap_or(self.len());
        let line_len = line_end.saturating_sub(line_start);
        let clamped = col.min(line_len.saturating_sub(1));
        line_start + clamped
    }

    pub(in crate::document) const fn move_left(&mut self) -> bool {
        self.desired_col = None;
        if self.cursor > 0 {
            self.cursor -= 1;
            true
        } else {
            false
        }
    }

    pub(in crate::document) fn move_right(&mut self) -> bool {
        self.desired_col = None;
        let len = self.len();
        if self.cursor < len {
            self.cursor += 1;
            true
        } else {
            false
        }
    }

    #[cfg(test)]
    pub(in crate::document) fn insert_char(&mut self, ch: char) -> Result<(), RiftError> {
        let character = Character::from(ch);
        self.insert_chars(&[character]);
        Ok(())
    }

    #[cfg(test)]
    pub(in crate::document) fn insert_str(&mut self, s: &str) -> Result<(), RiftError> {
        let chars: Vec<Character> = s.chars().map(Character::from).collect();
        self.insert_chars(&chars);
        Ok(())
    }

    pub(in crate::document) fn insert_chars(&mut self, chars: &[Character]) {
        crate::perf_span!(
            "buffer_mutate",
            crate::perf::PerfFields {
                tag: Some("insert"),
                bytes: Some(
                    u32::try_from(
                        chars
                            .iter()
                            .copied()
                            .map(Character::len_utf8)
                            .sum::<usize>()
                    )
                    .unwrap_or(u32::MAX),
                ),
                ..Default::default()
            }
        );
        self.log_char_edit(self.cursor, 0, chars.len());
        self.line_index.insert(self.cursor, chars);
        self.cursor += chars.len();
        self.revision += 1;
    }

    pub(in crate::document) fn delete_range(&mut self, start: usize, count: usize) -> bool {
        if count == 0 {
            return false;
        }
        let Some(end) = start.checked_add(count) else {
            return false;
        };
        if end > self.len() {
            return false;
        }
        crate::perf_span!(
            "buffer_mutate",
            crate::perf::PerfFields {
                tag: Some("delete"),
                bytes: Some(
                    u32::try_from(self.char_to_byte(end) - self.char_to_byte(start))
                        .unwrap_or(u32::MAX),
                ),
                ..Default::default()
            }
        );
        self.log_char_edit(start, count, 0);
        self.line_index.delete(start, count);
        if self.cursor >= end {
            self.cursor -= count;
        } else if self.cursor > start {
            self.cursor = start;
        }
        self.revision += 1;
        true
    }

    pub(in crate::document) fn replace_range(
        &mut self,
        start: usize,
        count: usize,
        chars: &[Character],
    ) -> bool {
        let Some(end) = start.checked_add(count) else {
            return false;
        };
        if end > self.len() {
            return false;
        }
        crate::perf_span!(
            "buffer_mutate",
            crate::perf::PerfFields {
                tag: Some("replace"),
                bytes: Some(
                    u32::try_from(
                        self.char_to_byte(end) - self.char_to_byte(start)
                            + chars
                                .iter()
                                .copied()
                                .map(Character::len_utf8)
                                .sum::<usize>(),
                    )
                    .unwrap_or(u32::MAX),
                ),
                ..Default::default()
            }
        );
        self.log_char_edit(start, count, chars.len());
        self.line_index.replace(start, count, chars);
        self.cursor = start + chars.len();
        self.revision += 1;
        true
    }

    #[cfg(test)]
    pub(in crate::document) fn delete_backward(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        self.cursor -= 1;
        self.log_char_edit(self.cursor, 1, 0);
        self.line_index.delete(self.cursor, 1);
        self.revision += 1;
        true
    }

    #[cfg(test)]
    pub(in crate::document) fn delete_forward(&mut self) -> bool {
        if self.cursor >= self.len() {
            return false;
        }
        self.log_char_edit(self.cursor, 1, 0);
        self.line_index.delete(self.cursor, 1);
        self.revision += 1;
        true
    }

    #[must_use]
    pub(crate) fn get_line(&self) -> usize {
        self.line_index.get_line_at(self.cursor)
    }

    #[must_use]
    pub fn get_total_lines(&self) -> usize {
        self.line_index.line_count()
    }

    #[must_use]
    pub(crate) fn last_real_line(&self) -> usize {
        let last = self.get_total_lines() - 1;
        if last > 0 && self.line_index.get_line_start(last) == self.len() {
            return last - 1;
        }
        last
    }

    pub(crate) fn byte_to_char(&self, byte_offset: usize) -> usize {
        self.line_index.byte_to_char(byte_offset)
    }

    pub(crate) fn char_to_byte(&self, char_index: usize) -> usize {
        self.line_index.char_to_byte(char_index)
    }

    #[must_use]
    #[cfg(all(feature = "plugins", feature = "treesitter"))]
    pub(crate) fn line_byte_range(&self, line_idx: usize) -> std::ops::Range<usize> {
        let (Some(start), Some(end)) = (
            self.line_index.get_start(line_idx),
            self.line_index.get_end(line_idx, self.len()),
        ) else {
            let len = self.byte_len();
            return len..len;
        };
        self.char_to_byte(start)..self.char_to_byte(end)
    }

    #[must_use]
    #[cfg(feature = "plugins")]
    pub(crate) fn line_text_chars(&self, row: usize) -> usize {
        let Some(start) = self.line_index.get_start(row) else {
            return 0;
        };
        let Some(end) = self.line_index.get_end(row, self.len()) else {
            return 0;
        };
        let ends_in_cr = end > start
            && matches!(
                self.char_at(end - 1),
                Some(Character::Unicode('\r') | Character::Control(b'\r'))
            );
        end - start - usize::from(ends_in_cr)
    }

    #[must_use]
    #[cfg(feature = "plugins")]
    pub(crate) fn char_col_to_byte_col(&self, row: usize, char_col: usize) -> usize {
        let start = self.line_index.get_line_start(row);
        let col = char_col.min(self.line_text_chars(row));
        self.char_to_byte(start + col) - self.char_to_byte(start)
    }

    #[must_use]
    #[cfg(feature = "plugins")]
    pub(crate) fn char_to_row_byte_col(&self, char_index: usize) -> (usize, usize) {
        let row = self.line_index.get_line_at(char_index);
        let start = self.line_index.get_line_start(row);
        (
            row,
            self.char_to_byte(char_index) - self.char_to_byte(start),
        )
    }

    #[must_use]
    #[cfg(feature = "plugins")]
    pub(crate) fn byte_col_to_char_col(&self, row: usize, byte_col: usize) -> Option<usize> {
        let start = self.line_index.get_line_start(row);
        let base = self.char_to_byte(start);
        let chars = self.line_text_chars(row);
        if self.char_to_byte(start + chars) - base < byte_col {
            return None;
        }
        let (mut lo, mut hi) = (0, chars);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.char_to_byte(start + mid) - base < byte_col {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        (self.char_to_byte(start + lo) - base == byte_col).then_some(lo)
    }

    #[must_use]
    pub fn get_line_bytes(&self, line_idx: usize) -> Vec<u8> {
        let Some(start) = self.line_index.get_start(line_idx) else {
            return Vec::new();
        };
        let Some(end) = self.line_index.get_end(line_idx, self.len()) else {
            return Vec::new();
        };

        if end <= start {
            return Vec::new();
        }

        self.line_index.bytes_range(start..end)
    }

    pub(crate) fn to_logical_bytes(&self) -> Vec<u8> {
        self.line_index.table.to_logical_bytes()
    }

    fn iter(&self) -> crate::buffer::rope::PieceTableIterator<'_> {
        self.line_index.table.iter()
    }

    pub(crate) fn iter_at(&self, pos: usize) -> crate::buffer::rope::PieceTableIterator<'_> {
        self.line_index.table.iter_at(pos)
    }

    pub(crate) fn char_at(&self, pos: usize) -> Option<Character> {
        if pos >= self.len() {
            None
        } else {
            Some(self.line_index.char_at(pos))
        }
    }

    #[cfg(any(debug_assertions, test))]
    pub(crate) fn check_invariants(&self, tier: crate::invariants::InvariantTier) -> Vec<String> {
        use crate::invariants::InvariantTier;

        let mut out = Vec::new();
        let len = self.len();
        if self.cursor > len {
            out.push(format!("cursor {} > buffer len {}", self.cursor, len));
        }

        let byte_len = self.byte_len();
        let cursor_byte = self.char_to_byte(len);
        if cursor_byte != byte_len {
            out.push(format!(
                "char_to_byte(len())={cursor_byte} != byte_len()={byte_len}"
            ));
        }

        if self.cursor <= len {
            let total_lines = self.get_total_lines();
            let line = self.line_index.get_line_at(self.cursor);
            if line >= total_lines {
                out.push(format!(
                    "get_line_at(cursor)={line} >= get_total_lines()={total_lines}"
                ));
            } else if let Some(start) = self.line_index.get_start(line) {
                if start > self.cursor {
                    out.push(format!(
                        "get_line_at(cursor={})={line} but get_start({line})={start} > cursor",
                        self.cursor
                    ));
                }
            }
        }

        if tier >= InvariantTier::Standard {
            out.extend(self.line_index.check_invariants());
        }
        if tier >= InvariantTier::Deep {
            out.extend(self.line_index.table.check_invariants());
        }
        out
    }

    pub(in crate::document) fn move_up(&mut self) -> bool {
        let current_line = self.get_line();
        if current_line == 0 {
            return false;
        }
        let col = self.latch_desired_col(self.col_on_line(current_line));
        self.cursor = self.char_pos_for_col(current_line - 1, col);
        true
    }

    pub(in crate::document) fn move_down(&mut self) -> bool {
        let current_line = self.get_line();
        let total_lines = self.get_total_lines();
        if current_line + 1 >= total_lines {
            return false;
        }
        let col = self.latch_desired_col(self.col_on_line(current_line));
        self.cursor = self.char_pos_for_col(current_line + 1, col);
        true
    }

    pub(in crate::document) const fn move_to_start(&mut self) {
        self.desired_col = None;
        self.cursor = 0;
    }

    pub(in crate::document) fn move_to_end(&mut self) {
        self.desired_col = None;
        self.cursor = self.len();
    }

    pub(in crate::document) fn move_to_line_start(&mut self) {
        self.desired_col = None;
        let line = self.get_line();
        if let Some(start) = self.line_index.get_start(line) {
            self.cursor = start;
        }
    }

    pub(in crate::document) fn move_to_line_end(&mut self) {
        self.desired_col = Some(usize::MAX);
        let line = self.get_line();
        if let Some(end) = self.line_index.get_end(line, self.len()) {
            self.cursor = end;
        }
    }

    pub(in crate::document) fn move_word_right(&mut self) -> bool {
        self.desired_col = None;
        movement::move_word_right(self)
    }

    pub(in crate::document) fn move_word_end(&mut self) -> bool {
        self.desired_col = None;
        movement::move_word_end(self)
    }

    pub(in crate::document) fn move_word_left(&mut self) -> bool {
        self.desired_col = None;
        movement::move_word_left(self)
    }

    pub(in crate::document) fn move_big_word_right(&mut self) -> bool {
        self.desired_col = None;
        movement::move_big_word_right(self)
    }

    pub(in crate::document) fn move_big_word_left(&mut self) -> bool {
        self.desired_col = None;
        movement::move_big_word_left(self)
    }

    pub(in crate::document) fn move_paragraph_forward(&mut self) -> bool {
        self.desired_col = None;
        movement::move_paragraph_forward(self)
    }

    pub(in crate::document) fn move_paragraph_backward(&mut self) -> bool {
        self.desired_col = None;
        movement::move_paragraph_backward(self)
    }

    pub(in crate::document) fn move_sentence_forward(&mut self) -> bool {
        self.desired_col = None;
        movement::move_sentence_forward(self)
    }

    pub(in crate::document) fn move_sentence_backward(&mut self) -> bool {
        self.desired_col = None;
        movement::move_sentence_backward(self)
    }
}

impl<'a> IntoIterator for &'a TextBuffer {
    type Item = Character;
    type IntoIter = crate::buffer::rope::PieceTableIterator<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl Display for TextBuffer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.line_index.table)
    }
}

impl BufferView for TextBuffer {
    fn len(&self) -> usize {
        self.len()
    }

    fn line_count(&self) -> usize {
        self.get_total_lines()
    }

    fn line_start(&self, line: usize) -> usize {
        self.line_index.get_line_start(line)
    }

    fn line_starts(&self, first_line: usize) -> impl Iterator<Item = usize> + '_ {
        self.line_index.line_starts(first_line)
    }

    type CharIter<'a> = crate::buffer::rope::PieceTableIterator<'a>;

    fn iter_at(&self, pos: usize) -> Self::CharIter<'_> {
        self.iter_at(pos)
    }

    type ChunkIter<'a> = crate::buffer::rope::PieceTableChunkIterator<'a>;

    fn iter_chunks_at(&self, pos: usize) -> Self::ChunkIter<'_> {
        self.line_index.table.iter_chunks_at(pos)
    }

    fn revision(&self) -> u64 {
        self.revision
    }

    fn line_cache(&self) -> Option<&std::cell::RefCell<crate::buffer::line_cache::LineCache>> {
        Some(&self.line_cache)
    }

    fn char_to_byte(&self, char_index: usize) -> usize {
        self.char_to_byte(char_index)
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

#[cfg(test)]
#[path = "movement_tests.rs"]
mod movement_tests;
