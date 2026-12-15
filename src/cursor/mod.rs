//! Software cursor: Normal/OperatorPending inverts a compositor cell (terminal
//! cursor hidden); Insert/Command/Search/Rename shows a real DECSCUSR bar.

use crate::character::Character;
use crate::color::Color;
use crate::layer::Cell;
use crate::mode::Mode;
use crate::num::{f64_to_usize, usize_to_f64};
use crate::time::{Instant, FRAME_INTERVAL};

#[cfg(test)]
mod tests;

#[must_use]
pub(crate) const fn is_software_cursor(mode: Mode) -> bool {
    matches!(mode, Mode::Normal | Mode::OperatorPending)
}

pub(crate) struct SoftCursor;

impl SoftCursor {
    #[must_use]
    pub(crate) fn block_cell(
        underlying: Option<&Cell>,
        cursor_color: Option<Color>,
        editor_fg: Option<Color>,
        editor_background: Option<Color>,
    ) -> Cell {
        let (under_fg, under_background, content) = underlying.map_or_else(
            || (None, None, Character::from(' ')),
            |c| (c.fg, c.bg, c.content),
        );

        let block_bg = cursor_color
            .or(under_fg)
            .or(editor_fg)
            .unwrap_or(Color::White);
        let block_text = under_background
            .or(editor_background)
            .unwrap_or(Color::Black);

        Cell::new(content).with_fg(block_text).with_bg(block_bg)
    }
}

/// Animates the software cursor toward its logical target using exponential smoothing.
pub(crate) struct CursorAnimator {
    row: f64,
    col: f64,
    target_row: usize,
    target_col: usize,
    initialized: bool,
    motion: Option<Motion>,
}

struct Motion {
    start: Instant,
    row: f64,
    col: f64,
    /// Fraction of the remaining distance per 16.67 ms.
    speed: f64,
}

// Screen coordinates stay far below 2^52, so the f64 conversion is exact.
fn coord(v: usize) -> f64 {
    usize_to_f64(v)
}

impl CursorAnimator {
    #[must_use]
    pub(crate) const fn new() -> Self {
        Self {
            row: 0.0,
            col: 0.0,
            target_row: 0,
            target_col: 0,
            initialized: false,
            motion: None,
        }
    }

    pub(crate) fn step(&mut self, row: usize, col: usize, speed: f64, now: Instant) {
        if !(speed > 0.0 && speed < 1.0) || !self.initialized {
            self.snap_to(row, col);
            return;
        }

        // Sample the previous trajectory before redirecting it. Sampling from
        // a fixed origin keeps extra paints from changing the rounded cell.
        if let Some(motion) = &self.motion {
            let frames = now
                .saturating_duration_since(motion.start)
                .div_duration_f64(FRAME_INTERVAL);
            let factor = -((-motion.speed).ln_1p() * frames).exp_m1();
            self.row = motion.row + (coord(self.target_row) - motion.row) * factor;
            self.col = motion.col + (coord(self.target_col) - motion.col) * factor;
            if self.at_target() {
                self.snap_to(self.target_row, self.target_col);
            } else if speed.to_bits() != motion.speed.to_bits() {
                self.start_motion(speed, now);
            }
        }

        if (row, col) != (self.target_row, self.target_col) {
            self.target_row = row;
            self.target_col = col;
            // Give input one immediate step, regardless of the preceding idle time.
            self.row += (coord(row) - self.row) * speed;
            self.col += (coord(col) - self.col) * speed;
            if self.at_target() {
                self.snap_to(row, col);
            } else {
                self.start_motion(speed, now);
            }
        }
    }

    fn start_motion(&mut self, speed: f64, start: Instant) {
        self.motion = Some(Motion {
            start,
            row: self.row,
            col: self.col,
            speed,
        });
    }

    fn at_target(&self) -> bool {
        (self.row - coord(self.target_row)).abs() < 0.5
            && (self.col - coord(self.target_col)).abs() < 0.5
    }

    pub(crate) fn snap_to(&mut self, row: usize, col: usize) {
        self.row = coord(row);
        self.col = coord(col);
        self.target_row = row;
        self.target_col = col;
        self.initialized = true;
        self.motion = None;
    }

    #[must_use]
    pub(crate) fn display_pos(&self) -> (usize, usize) {
        (
            f64_to_usize(self.row.round()),
            f64_to_usize(self.col.round()),
        )
    }

    #[must_use]
    pub(crate) const fn is_animating(&self) -> bool {
        self.motion.is_some()
    }

    pub(crate) const fn reset(&mut self) {
        self.initialized = false;
        self.motion = None;
    }
}

impl Default for CursorAnimator {
    fn default() -> Self {
        Self::new()
    }
}
