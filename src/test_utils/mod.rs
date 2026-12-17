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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct VtStyle {
    fg: Option<[u16; 4]>,
    bg: Option<[u16; 4]>,
    attrs: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct VtCell {
    pub(crate) ch: char,
    pub(crate) style: VtStyle,
}

impl VtCell {
    const fn blank(bg: Option<[u16; 4]>) -> Self {
        Self {
            ch: ' ',
            style: VtStyle {
                fg: None,
                bg,
                attrs: 0,
            },
        }
    }
}

pub(crate) struct VtScreen {
    pub(crate) rows: usize,
    pub(crate) cols: usize,
    pub(crate) cells: Vec<VtCell>,
    cursor: (usize, usize),
    style: VtStyle,
    region: (usize, usize),
}

impl VtScreen {
    #[must_use]
    pub(crate) fn new(rows: usize, cols: usize) -> Self {
        Self {
            rows,
            cols,
            cells: vec![VtCell::blank(None); rows * cols],
            cursor: (0, 0),
            style: VtStyle::default(),
            region: (0, rows.saturating_sub(1)),
        }
    }

    pub(crate) fn resize(&mut self, rows: usize, cols: usize) {
        *self = Self::new(rows, cols);
    }

    #[must_use]
    pub(crate) fn text(&self) -> String {
        self.cells
            .chunks(self.cols.max(1))
            .map(|row| row.iter().map(|c| c.ch).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn put(&mut self, ch: char) {
        let (row, col) = self.cursor;
        if row < self.rows && col < self.cols {
            self.cells[row * self.cols + col] = VtCell {
                ch,
                style: self.style,
            };
        }
        self.cursor.1 += 1;
    }

    fn scroll(&mut self, amount: usize, up: bool) {
        let (top, bottom) = self.region;
        if bottom >= self.rows || top > bottom {
            return;
        }
        let cols = self.cols;
        let n = (bottom - top + 1).min(amount);
        let region = &mut self.cells[top * cols..(bottom + 1) * cols];
        if up {
            region.rotate_left(n * cols);
        } else {
            region.rotate_right(n * cols);
        }
        let blank = VtCell::blank(self.style.bg);
        let len = region.len();
        let cleared = if up {
            &mut region[len - n * cols..]
        } else {
            &mut region[..n * cols]
        };
        cleared.fill(blank);
    }

    fn sgr(&mut self, params: &[u16]) {
        let params = if params.is_empty() { &[0][..] } else { params };
        let mut i = 0;
        while i < params.len() {
            let p = params[i];
            let mut color = |target: &mut Option<[u16; 4]>| match params.get(i + 1) {
                Some(5) => {
                    *target = Some([5, params.get(i + 2).copied().unwrap_or(0), 0, 0]);
                    i += 2;
                }
                Some(2) => {
                    let at = |k: usize| params.get(i + k).copied().unwrap_or(0);
                    *target = Some([2, at(2), at(3), at(4)]);
                    i += 4;
                }
                _ => {}
            };
            match p {
                0 => self.style = VtStyle::default(),
                1 | 3 | 4 | 7 | 9 => self.style.attrs |= 1 << p,
                22 => self.style.attrs &= !(1 << 1),
                23 | 24 | 27 | 29 => self.style.attrs &= !(1 << (p - 20)),
                30..=37 | 90..=97 => self.style.fg = Some([0, p, 0, 0]),
                40..=47 | 100..=107 => self.style.bg = Some([0, p, 0, 0]),
                38 => color(&mut self.style.fg),
                48 => color(&mut self.style.bg),
                39 => self.style.fg = None,
                49 => self.style.bg = None,
                _ => {}
            }
            i += 1;
        }
    }

    fn control(&mut self, private: bool, params: &[u16], fin: char) {
        if private {
            return;
        }
        let arg = |i: usize, default: u16| match params.get(i) {
            Some(&0) | None => usize::from(default),
            Some(&v) => usize::from(v),
        };
        match fin {
            'm' => self.sgr(params),
            'r' => {
                self.region = if params.is_empty() {
                    (0, self.rows.saturating_sub(1))
                } else {
                    (arg(0, 1) - 1, arg(1, 1) - 1)
                };
                self.cursor = (0, 0);
            }
            'S' => self.scroll(arg(0, 1), true),
            'T' => self.scroll(arg(0, 1), false),
            'H' => self.cursor = (arg(0, 1) - 1, arg(1, 1) - 1),
            _ => {}
        }
    }
}

impl TerminalBackend for VtScreen {
    fn init(&mut self) -> Result<(), RiftError> {
        Ok(())
    }

    fn deinit(&mut self) {}

    fn poll(&mut self, _duration: std::time::Duration) -> Result<bool, RiftError> {
        Ok(false)
    }

    fn read_event(&mut self) -> Result<Option<InputEvent>, RiftError> {
        Ok(None)
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), RiftError> {
        let text = String::from_utf8_lossy(bytes);
        let mut chars = text.chars();
        while let Some(ch) = chars.next() {
            if ch != '\x1b' {
                self.put(ch);
                continue;
            }
            if chars.next() != Some('[') {
                continue;
            }
            let mut private = false;
            let mut params = Vec::new();
            let mut current: Option<u16> = None;
            for c in chars.by_ref() {
                match c {
                    '0'..='9' => {
                        let digit = u16::try_from(c.to_digit(10).unwrap_or(0)).unwrap_or(0);
                        current = Some(current.unwrap_or(0) * 10 + digit);
                    }
                    ';' => params.push(current.take().unwrap_or(0)),
                    '\x40'..='\x7e' => {
                        if let Some(value) = current.take() {
                            params.push(value);
                        }
                        self.control(private, &params, c);
                        break;
                    }
                    _ => private = true,
                }
            }
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), RiftError> {
        Ok(())
    }

    fn get_size(&self) -> Result<Size, RiftError> {
        Ok(Size {
            rows: u16::try_from(self.rows).unwrap_or(u16::MAX),
            cols: u16::try_from(self.cols).unwrap_or(u16::MAX),
        })
    }

    fn clear_screen(&mut self) -> Result<(), RiftError> {
        self.cells.fill(VtCell::blank(self.style.bg));
        Ok(())
    }

    fn move_cursor(&mut self, row: u16, col: u16) -> Result<(), RiftError> {
        self.cursor = (usize::from(row), usize::from(col));
        Ok(())
    }

    fn hide_cursor(&mut self) -> Result<(), RiftError> {
        Ok(())
    }

    fn show_cursor(&mut self) -> Result<(), RiftError> {
        Ok(())
    }

    fn clear_to_end_of_line(&mut self) -> Result<(), RiftError> {
        let (row, col) = self.cursor;
        if row < self.rows && col < self.cols {
            let blank = VtCell::blank(self.style.bg);
            self.cells[row * self.cols + col..(row + 1) * self.cols].fill(blank);
        }
        Ok(())
    }

    fn set_cursor_shape(&mut self, _shape: CursorShape) -> Result<(), RiftError> {
        Ok(())
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
