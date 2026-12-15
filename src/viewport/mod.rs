//! Viewport management
//! Handles the visible portion of the text buffer
//!
//! The viewport is a read-only window into buffer content, sized to the terminal, that never
//! mutates the buffer; it keeps the cursor visible and stays independent of rendering mechanics.

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ScrollPosition {
    pub(crate) top_line: usize,
    pub(crate) top_visual_row: usize,
    pub(crate) left_col: usize,
}

/// Viewport manages which portion of the buffer is visible
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Viewport {
    /// Top line of the visible area (0-indexed)
    top_line: usize,
    /// Previous top line (for detecting scroll changes)
    prev_top_line: usize,
    /// Top visual row when soft-wrap is active (0-indexed)
    top_visual_row: usize,
    /// Previous top visual row (for detecting scroll changes in wrap mode)
    prev_top_visual_row: usize,
    /// Whether this is the first update (for initial render)
    first_update: bool,
    /// Leftmost visible column (0-indexed)
    left_col: usize,
    /// Previous left column (for detecting scroll changes)
    prev_left_col: usize,
    /// Number of visible rows
    visible_rows: usize,
    /// Number of visible columns
    visible_cols: usize,
    /// Fractional scroll offset in [0.0, 1.0) below `top_line`; no current
    /// caller reads this, and `top_line()` stays integer-only.
    sub_line_offset: f64,
    /// Smooth-scroll animations toward the scroll target. While one runs,
    /// `top_line`/`top_visual_row` hold the row shown in this frame.
    line_tween: Option<crate::motion::Tween>,
    visual_tween: Option<crate::motion::Tween>,
    /// A scroll position set by a plugin, held until the cursor moves.
    pin: Option<Pin>,
    /// Length in ms of the next scroll animation, replacing the setting once.
    next_duration: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Pin {
    /// The position to show; `top_line` holds the animated row between frames.
    scroll: ScrollPosition,
    /// Line and visual row shown before the pin, so the move animates from them.
    from: Option<(usize, usize)>,
    /// Where the cursor was on the first frame of the pin.
    cursor: Option<(usize, usize)>,
}

/// Jumps up to this many rows apply at once: animating a one-line scroll
/// would only delay the line the user asked to see.
const SMOOTH_SCROLL_MIN_ROWS: usize = 3;

impl Viewport {
    #[must_use]
    pub(crate) const fn new(rows: usize, cols: usize) -> Self {
        Self {
            top_line: 0,
            prev_top_line: 0,
            top_visual_row: 0,
            prev_top_visual_row: 0,
            first_update: true,
            visible_cols: cols,
            left_col: 0,
            prev_left_col: 0,
            visible_rows: rows,
            sub_line_offset: 0.0,
            line_tween: None,
            visual_tween: None,
            pin: None,
            next_duration: None,
        }
    }

    /// Show `scroll` until the cursor moves, instead of following the cursor.
    /// The move animates over `duration` ms, or the scroll setting when `None`.
    #[cfg(feature = "plugins")]
    pub(crate) fn pin_scroll(&mut self, scroll: ScrollPosition, duration: Option<u64>) {
        let from = self
            .pin
            .and_then(|pin| pin.from)
            .unwrap_or((self.top_line, self.top_visual_row));
        self.top_line = scroll.top_line;
        self.top_visual_row = scroll.top_visual_row;
        self.left_col = scroll.left_col;
        self.pin = Some(Pin {
            scroll,
            from: Some(from),
            cursor: None,
        });
        self.next_duration = duration;
    }

    /// Keep a pinned scroll while the cursor stays where the pin found it.
    /// `Some` holds the pin: its target, and the rows shown before it on its
    /// first frame.
    fn hold_pin(
        &mut self,
        cursor: (usize, usize),
    ) -> Option<(ScrollPosition, Option<(usize, usize)>)> {
        let pin = self.pin.as_mut()?;
        if *pin.cursor.get_or_insert(cursor) != cursor {
            self.pin = None;
            return None;
        }
        Some((pin.scroll, pin.from.take()))
    }

    /// Turn the scroll target set by [`Self::update`]/[`Self::update_visual`]
    /// into the row shown this frame. `first` is their return value: a full
    /// redraw jumps straight to the target.
    pub(crate) fn settle(
        &mut self,
        frame: &crate::motion::Frame,
        settings: &crate::motion::MotionSettings,
        first: bool,
    ) {
        // A requested duration also animates the short scrolls that would snap.
        let (ms, min_rows) = self
            .next_duration
            .take()
            .map_or((settings.scroll_duration, SMOOTH_SCROLL_MIN_ROWS), |ms| {
                (ms, 1)
            });
        let duration = std::time::Duration::from_millis(ms);
        let animate = !first && frame.enabled && !duration.is_zero();
        // A retarget starts from the row in motion, not the rounded one.
        let shown = |tween: Option<crate::motion::Tween>, prev: usize| {
            tween.map_or_else(|| crate::num::usize_to_f64(prev), |t| t.value(frame.now))
        };
        let line_from = shown(self.line_tween, self.prev_top_line);
        let visual_from = shown(self.visual_tween, self.prev_top_visual_row);
        self.top_line = Self::step_tween(
            &mut self.line_tween,
            line_from,
            self.prev_top_line,
            self.top_line,
            animate,
            frame,
            (duration, min_rows),
        );
        self.top_visual_row = Self::step_tween(
            &mut self.visual_tween,
            visual_from,
            self.prev_top_visual_row,
            self.top_visual_row,
            animate,
            frame,
            (duration, min_rows),
        );
    }

    fn step_tween(
        tween: &mut Option<crate::motion::Tween>,
        from: f64,
        shown: usize,
        target: usize,
        animate: bool,
        frame: &crate::motion::Frame,
        (duration, min_rows): (std::time::Duration, usize),
    ) -> usize {
        use crate::num::{f64_to_usize, usize_to_f64};
        let goal = usize_to_f64(target);
        if !animate {
            *tween = None;
            return target;
        }
        if tween.is_none_or(|t| t.to.to_bits() != goal.to_bits()) {
            *tween = (shown.abs_diff(target) >= min_rows || tween.is_some())
                .then(|| crate::motion::Tween::new(from, goal, frame.now, duration));
        }
        let Some(active) = *tween else {
            return target;
        };
        if active.done(frame.now) {
            *tween = None;
            return target;
        }
        frame.request_frame();
        f64_to_usize(active.value(frame.now).round())
    }

    /// Update viewport based on cursor position and total lines, keeping the cursor vertically
    /// centered. Returns true if a full redraw is required; plain scrolls diff through the double-buffer.
    pub(crate) fn update(
        &mut self,
        cursor_line: usize,
        cursor_col: usize,
        total_lines: usize,
        gutter_width: usize,
    ) -> bool {
        self.prev_top_line = self.top_line;
        self.prev_left_col = self.left_col;
        // Only the line axis moves here; a stale visual row would animate a
        // scroll nobody made.
        self.prev_top_visual_row = self.top_visual_row;
        let was_first = self.first_update;
        self.first_update = false;
        if let Some((scroll, from)) = self.hold_pin((cursor_line, cursor_col)) {
            if let Some((line, _)) = from {
                self.prev_top_line = line;
            }
            self.top_line = scroll.top_line;
            self.left_col = scroll.left_col;
            return was_first;
        }

        // --- Vertical: keep cursor centered ---
        let content_rows = self.visible_rows.saturating_sub(1);
        let half = content_rows / 2;
        let ideal_top = cursor_line.saturating_sub(half);
        let max_top = total_lines.saturating_sub(content_rows);
        self.top_line = ideal_top.min(max_top);
        self.sub_line_offset = 0.0;

        // --- Horizontal: scroll just enough to keep cursor visible ---
        let content_width = self.visible_cols.saturating_sub(gutter_width);
        if content_width > 0 {
            if cursor_col < self.left_col {
                self.left_col = cursor_col;
            } else if cursor_col >= self.left_col + content_width {
                self.left_col = cursor_col.saturating_sub(content_width.saturating_sub(1));
            }
        }

        was_first
    }

    /// Soft-wrap variant of [`Self::update`]; same full-redraw return contract.
    pub(crate) fn update_visual(
        &mut self,
        cursor_visual_row: usize,
        cursor_visual_col: usize,
        total_visual_rows: usize,
        _gutter_width: usize,
    ) -> bool {
        self.prev_top_visual_row = self.top_visual_row;
        // Only the visual axis moves here; see `update`.
        self.prev_top_line = self.top_line;
        let was_first = self.first_update;
        self.first_update = false;
        if let Some((scroll, from)) = self.hold_pin((cursor_visual_row, cursor_visual_col)) {
            if let Some((_, visual)) = from {
                self.prev_top_visual_row = visual;
            }
            self.top_visual_row = scroll.top_visual_row;
            self.left_col = 0;
            self.prev_left_col = 0;
            return was_first;
        }

        let content_rows = self.visible_rows.saturating_sub(1);
        let half = content_rows / 2;
        let ideal_top = cursor_visual_row.saturating_sub(half);
        let max_top = total_visual_rows.saturating_sub(content_rows);
        self.top_visual_row = ideal_top.min(max_top);
        self.sub_line_offset = 0.0;

        self.left_col = 0;
        self.prev_left_col = 0;

        was_first
    }

    /// Get the previous top line (before last update)
    #[must_use]
    pub(crate) const fn prev_top_line(&self) -> usize {
        self.prev_top_line
    }

    /// Get the previous top visual row (before last update)
    #[must_use]
    pub(crate) const fn prev_top_visual_row(&self) -> usize {
        self.prev_top_visual_row
    }

    /// Get the previous leftmost visible column (before last update)
    #[must_use]
    pub(crate) const fn prev_left_col(&self) -> usize {
        self.prev_left_col
    }

    #[must_use]
    pub(crate) const fn top_line(&self) -> usize {
        self.top_line
    }

    #[must_use]
    pub(crate) const fn top_visual_row(&self) -> usize {
        self.top_visual_row
    }

    /// Get the leftmost visible column
    #[must_use]
    pub(crate) const fn left_col(&self) -> usize {
        self.left_col
    }

    #[must_use]
    pub(crate) const fn visible_rows(&self) -> usize {
        self.visible_rows
    }

    #[must_use]
    pub(crate) const fn visible_cols(&self) -> usize {
        self.visible_cols
    }

    pub(crate) const fn set_size(&mut self, rows: usize, cols: usize) {
        self.visible_rows = rows;
        self.visible_cols = cols;
    }

    pub(crate) const fn set_scroll_position(&mut self, scroll: ScrollPosition) {
        self.pin = None;
        self.top_line = scroll.top_line;
        self.top_visual_row = scroll.top_visual_row;
        self.left_col = scroll.left_col;
        self.sub_line_offset = 0.0;
        self.first_update = true;
    }

    #[must_use]
    pub(crate) const fn scroll_position(&self) -> ScrollPosition {
        ScrollPosition {
            top_line: self.top_line,
            top_visual_row: self.top_visual_row,
            left_col: self.left_col,
        }
    }

    #[cfg(test)]
    /// Fractional scroll offset in [0.0, 1.0] below `top_line`. Always 0.0
    /// until a future renderer calls `set_sub_line_offset`.
    #[must_use]
    const fn sub_line_offset(&self) -> f64 {
        self.sub_line_offset
    }

    #[cfg(test)]
    /// Set the fractional scroll offset below `top_line`, clamped to
    /// [0.0, 1.0]. Does not itself move `top_line`.
    const fn set_sub_line_offset(&mut self, offset: f64) {
        self.sub_line_offset = offset.clamp(0.0, 1.0);
    }

    pub(crate) const fn mark_needs_full_redraw(&mut self) {
        self.first_update = true;
        self.prev_top_visual_row = self.top_visual_row;
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
