//! Shared testing helpers and mocks (e.g. `MockTerminal`), available to any
//! test module in the crate via `use crate::test_utils::MockTerminal;`.

/// Test utilities introduce no production-only behavior; tests assert
/// invariants, not implementation details.
use crate::error::RiftError;
use crate::key::InputEvent;
use crate::term::{CursorShape, Size, TerminalBackend};

#[must_use]
pub(crate) fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        if chars.next() == Some('[') {
            for c in chars.by_ref() {
                if ('\x40'..='\x7e').contains(&c) {
                    break;
                }
            }
        }
    }
    out
}

/// Mock `TerminalBackend` for testing; records writes, cursor moves and
/// visibility changes, flushes, and clear-screen calls for later assertion.
pub(crate) struct MockTerminal {
    pub(crate) writes: Vec<Vec<u8>>,
    pub(crate) cursor_moves: Vec<(u16, u16)>,
    pub(crate) cursor_shows: usize,
    pub(crate) cursor_hides: usize,
    pub(crate) flushes: usize,
    pub(crate) clear_screen_calls: usize,
    pub(crate) size: (u16, u16),
}

impl MockTerminal {
    /// Create a new mock terminal with specified dimensions
    #[must_use]
    pub(crate) fn new(rows: u16, cols: u16) -> Self {
        Self {
            writes: Vec::new(),
            cursor_moves: Vec::new(),
            cursor_shows: 0,
            cursor_hides: 0,
            flushes: 0,
            clear_screen_calls: 0,
            size: (rows, cols),
        }
    }

    /// Get all written bytes as a single vector
    #[must_use]
    fn get_written_bytes(&self) -> Vec<u8> {
        self.writes.iter().flatten().copied().collect()
    }

    /// Get all written bytes as a string (lossy UTF-8 conversion)
    #[must_use]
    pub(crate) fn get_written_string(&self) -> String {
        String::from_utf8_lossy(&self.get_written_bytes()).to_string()
    }

    /// Clear all recorded operations (useful for testing multiple renders)
    pub(crate) fn clear(&mut self) {
        self.writes.clear();
        self.cursor_moves.clear();
        self.cursor_shows = 0;
        self.cursor_hides = 0;
        self.flushes = 0;
        self.clear_screen_calls = 0;
    }
}

impl TerminalBackend for MockTerminal {
    fn init(&mut self) -> Result<(), RiftError> {
        Ok(())
    }

    fn deinit(&mut self) {}

    fn poll(&mut self, _duration: std::time::Duration) -> Result<bool, RiftError> {
        Ok(false)
    }

    fn read_event(&mut self) -> Result<Option<InputEvent>, RiftError> {
        Err("Not implemented in mock".into())
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), RiftError> {
        self.writes.push(bytes.to_vec());
        Ok(())
    }

    fn flush(&mut self) -> Result<(), RiftError> {
        self.flushes += 1;
        Ok(())
    }

    fn get_size(&self) -> Result<Size, RiftError> {
        Ok(Size {
            rows: self.size.0,
            cols: self.size.1,
        })
    }

    fn clear_screen(&mut self) -> Result<(), RiftError> {
        self.clear_screen_calls += 1;
        Ok(())
    }

    fn move_cursor(&mut self, row: u16, col: u16) -> Result<(), RiftError> {
        self.cursor_moves.push((row, col));
        Ok(())
    }

    fn hide_cursor(&mut self) -> Result<(), RiftError> {
        self.cursor_hides += 1;
        Ok(())
    }

    fn show_cursor(&mut self) -> Result<(), RiftError> {
        self.cursor_shows += 1;
        Ok(())
    }

    fn clear_to_end_of_line(&mut self) -> Result<(), RiftError> {
        Ok(())
    }

    fn set_cursor_shape(&mut self, _shape: CursorShape) -> Result<(), RiftError> {
        Ok(())
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
