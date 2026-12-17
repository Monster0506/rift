//! Layer compositing: UI components render independently onto z-ordered
//! layers (lowest first); transparent cells show through to the layer below.

use crate::character::Character;
use crate::color::Color;
use crate::error::RiftError;
use crate::screen_buffer::{DoubleBuffer, FrameStats};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;

/// A rectangular region
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Rect {
    pub(crate) start_row: usize,
    pub(crate) start_col: usize,
    pub(crate) end_row: usize,
    pub(crate) end_col: usize,
}

impl Rect {
    /// Create a new rectangle
    #[must_use]
    pub(crate) const fn new(
        start_row: usize,
        start_col: usize,
        end_row: usize,
        end_col: usize,
    ) -> Self {
        Self {
            start_row,
            start_col,
            end_row,
            end_col,
        }
    }
    /// Check if two rects intersect
    #[must_use]
    pub(crate) const fn intersects(&self, other: &Self) -> bool {
        self.start_row <= other.end_row
            && self.end_row >= other.start_row
            && self.start_col <= other.end_col
            && self.end_col >= other.start_col
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ColSpan {
    pub(crate) start: usize,
    pub(crate) end: usize,
}

impl ColSpan {
    pub(crate) const EMPTY: Self = Self {
        start: usize::MAX,
        end: 0,
    };

    #[must_use]
    pub(crate) const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    #[must_use]
    pub(crate) const fn full(cols: usize) -> Self {
        if cols == 0 {
            Self::EMPTY
        } else {
            Self::new(0, cols - 1)
        }
    }

    #[must_use]
    pub(crate) const fn is_empty(self) -> bool {
        self.start > self.end
    }

    pub(crate) fn include(&mut self, col: usize) {
        self.start = self.start.min(col);
        self.end = self.end.max(col);
    }

    pub(crate) fn merge(&mut self, other: Self) {
        self.start = self.start.min(other.start);
        self.end = self.end.max(other.end);
    }

    #[must_use]
    pub(crate) const fn intersects(self, other: Self) -> bool {
        !self.is_empty() && !other.is_empty() && self.start <= other.end && other.start <= self.end
    }

    #[must_use]
    pub(crate) const fn covers(self, other: Self) -> bool {
        other.is_empty() || (self.start <= other.start && other.end <= self.end)
    }

    #[must_use]
    pub(crate) fn clip(self, cols: usize) -> Self {
        if cols == 0 || self.is_empty() || self.start >= cols {
            Self::EMPTY
        } else {
            Self::new(self.start, self.end.min(cols - 1))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RowShift {
    pub(crate) top: usize,
    pub(crate) bottom: usize,
    pub(crate) cols: ColSpan,
    pub(crate) delta: isize,
}

impl RowShift {
    const fn len(&self) -> usize {
        self.bottom - self.top + 1
    }

    #[must_use]
    pub(crate) const fn source(&self, row: usize) -> usize {
        let n = self.len();
        let k = self.delta.unsigned_abs() % n;
        let i = row - self.top;
        self.top
            + if self.delta > 0 {
                (i + k) % n
            } else {
                (i + n - k) % n
            }
    }

    #[must_use]
    pub(crate) const fn exposed(&self) -> std::ops::Range<usize> {
        let k = self.delta.unsigned_abs();
        if self.delta > 0 {
            self.bottom + 1 - k..self.bottom + 1
        } else {
            self.top..self.top + k
        }
    }

    #[must_use]
    pub(crate) const fn is_full_width(&self, cols: usize) -> bool {
        self.cols.start == 0 && self.cols.end + 1 >= cols
    }

    #[must_use]
    pub(crate) const fn fits(&self, rows: usize, cols: usize) -> bool {
        self.top < self.bottom
            && self.bottom < rows
            && !self.cols.is_empty()
            && self.cols.end < cols
            && self.delta != 0
            && self.delta.unsigned_abs() < self.len()
    }

    fn rotate<T>(&self, rows: &mut [T]) {
        let region = &mut rows[self.top..=self.bottom];
        let k = self.delta.unsigned_abs();
        if self.delta > 0 {
            region.rotate_left(k);
        } else {
            region.rotate_right(k);
        }
    }

    pub(crate) fn rotate_spans(&self, spans: &mut [ColSpan], width: usize) {
        if self.is_full_width(width) {
            self.rotate(spans);
            return;
        }
        let old = spans[self.top..=self.bottom].to_vec();
        for (i, span) in spans[self.top..=self.bottom].iter_mut().enumerate() {
            span.merge(old[self.source(self.top + i) - self.top]);
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct RowGrid<T> {
    cells: Vec<T>,
    order: Vec<usize>,
    cols: usize,
}

impl<T: Copy> RowGrid<T> {
    pub(crate) fn new(rows: usize, cols: usize, value: T) -> Self {
        Self {
            cells: vec![value; rows * cols],
            order: (0..rows).collect(),
            cols,
        }
    }

    pub(crate) fn row(&self, row: usize) -> &[T] {
        let start = self.order[row] * self.cols;
        &self.cells[start..start + self.cols]
    }

    pub(crate) fn row_mut(&mut self, row: usize) -> &mut [T] {
        let start = self.order[row] * self.cols;
        &mut self.cells[start..start + self.cols]
    }

    #[cfg(test)]
    pub(crate) fn fill(&mut self, value: T) {
        self.cells.fill(value);
    }

    pub(crate) fn copy_from(&mut self, other: &Self) {
        self.cells.clone_from(&other.cells);
        self.order.clone_from(&other.order);
        self.cols = other.cols;
    }

    #[cfg(any(debug_assertions, test))]
    pub(crate) fn cell_count(&self) -> usize {
        self.cells.len()
    }

    pub(crate) fn rotate(&mut self, shift: &RowShift) {
        if shift.is_full_width(self.cols) {
            shift.rotate(&mut self.order);
            return;
        }
        let (start, end) = (shift.cols.start, shift.cols.end + 1);
        let mut moved: Vec<T> = Vec::with_capacity(shift.len() * (end - start));
        for row in shift.top..=shift.bottom {
            moved.extend_from_slice(&self.row(row)[start..end]);
        }
        let k = shift.delta.unsigned_abs() * (end - start);
        if shift.delta > 0 {
            moved.rotate_left(k);
        } else {
            moved.rotate_right(k);
        }
        for (row, chunk) in (shift.top..=shift.bottom).zip(moved.chunks_exact(end - start)) {
            self.row_mut(row)[start..end].copy_from_slice(chunk);
        }
    }

    pub(crate) fn resized(&self, rows: usize, cols: usize, value: T) -> Self {
        let mut grid = Self::new(rows, cols, value);
        let keep = self.cols.min(cols);
        for row in 0..self.order.len().min(rows) {
            grid.row_mut(row)[..keep].copy_from_slice(&self.row(row)[..keep]);
        }
        grid
    }

    #[cfg(test)]
    pub(crate) fn contiguous(&mut self) -> &[T] {
        if self.order.iter().enumerate().any(|(i, &row)| i != row) {
            let mut cells = Vec::with_capacity(self.cells.len());
            for row in 0..self.order.len() {
                cells.extend_from_slice(self.row(row));
            }
            self.cells = cells;
            self.order = (0..self.order.len()).collect();
        }
        &self.cells
    }
}

/// Layer priority - higher values render on top
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct LayerPriority(pub u8);

impl LayerPriority {
    /// Main text buffer content
    pub(crate) const CONTENT: Self = Self(0);
    /// Status line at the bottom of the screen
    pub(crate) const STATUS_BAR: Self = Self(10);
    /// Floating windows like command line, dialogs
    pub(crate) const FLOATING_WINDOW: Self = Self(20);
    #[cfg(feature = "plugins")]
    pub(crate) const PLUGIN_FLOAT: Self = Self(25);
    /// Popup menus like autocomplete
    #[cfg(any(feature = "plugins", feature = "lsp", test))]
    pub(crate) const POPUP: Self = Self(30);
    pub(crate) const EXPLORER_DIFF: Self = Self(40);
    pub(crate) const COMPLETION: Self = Self(45);
    pub(crate) const ANNOTATION_TOOLTIP: Self = Self(50);
    pub(crate) const CLIPBOARD_TOOLTIP: Self = Self(55);
    /// Notifications
    pub(crate) const NOTIFICATION: Self = Self(60);
    /// Software cursor
    pub(crate) const CURSOR: Self = Self(100);
}

/// Text rendering attributes that compose on top of fg/bg color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
// One byte keeps `Cell` small and makes style equality a single integer compare.
pub struct CellAttrs(u8);

impl CellAttrs {
    pub(crate) const BOLD: Self = Self(0x01);
    pub(crate) const ITALIC: Self = Self(0x02);
    pub const UNDERLINE: Self = Self(0x04);
    pub(crate) const STRIKE: Self = Self(0x08);
    pub(crate) const REVERSE: Self = Self(0x10);

    /// Attribute names used by Lua style tables and serialized output, in bit order.
    pub(crate) const NAMED: [(&'static str, Self); 5] = [
        ("bold", Self::BOLD),
        ("italic", Self::ITALIC),
        ("underline", Self::UNDERLINE),
        ("strike", Self::STRIKE),
        ("reverse", Self::REVERSE),
    ];

    #[must_use]
    pub(crate) fn is_empty(self) -> bool {
        self == Self::default()
    }

    /// True when every attribute in `other` is also set.
    #[must_use]
    const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// Both sets of attributes (an underline composes over syntax bold/italic).
    #[must_use]
    pub(crate) const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[must_use]
    pub(crate) const fn is_bold(self) -> bool {
        self.contains(Self::BOLD)
    }

    #[must_use]
    pub(crate) const fn is_italic(self) -> bool {
        self.contains(Self::ITALIC)
    }

    #[must_use]
    pub(crate) const fn is_underline(self) -> bool {
        self.contains(Self::UNDERLINE)
    }

    #[must_use]
    pub(crate) const fn is_strike(self) -> bool {
        self.contains(Self::STRIKE)
    }

    #[must_use]
    pub(crate) const fn is_reverse(self) -> bool {
        self.contains(Self::REVERSE)
    }
}

impl Serialize for CellAttrs {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(
            Self::NAMED
                .iter()
                .filter(|(_, flag)| self.contains(*flag))
                .map(|(name, _)| *name),
        )
    }
}

impl<'de> Deserialize<'de> for CellAttrs {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let names = Vec::<String>::deserialize(deserializer)?;
        let mut attrs = Self::default();
        for name in names {
            let Some(&(_, flag)) = Self::NAMED.iter().find(|(known, _)| *known == name) else {
                return Err(D::Error::custom(format!("unknown text attribute `{name}`")));
            };
            attrs = attrs.union(flag);
        }
        Ok(attrs)
    }
}

/// A fully-resolved cell style: optional fg/bg plus text attributes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct CellStyle {
    pub(crate) fg: Option<Color>,
    pub(crate) bg: Option<Color>,
    pub(crate) attrs: CellAttrs,
}

/// A cell in the terminal buffer
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    /// The character to display
    pub(crate) content: Character,
    /// Foreground color (None = default)
    pub(crate) fg: Option<Color>,
    /// Background color (None = default)
    pub(crate) bg: Option<Color>,
    /// Text attributes (bold/italic/underline/strike/reverse).
    pub(crate) attrs: CellAttrs,
}

impl Cell {
    /// Create a new cell with the given character
    #[must_use]
    pub fn new(ch: Character) -> Self {
        Self {
            content: ch,
            fg: None,
            bg: None,
            attrs: CellAttrs::default(),
        }
    }

    /// Convert cell content to char (best effort)
    #[must_use]
    pub(crate) const fn to_char(self) -> char {
        self.content.to_char_lossy()
    }

    /// Create a new cell with UTF-8 content
    /// Note: This expects a single char bytes, or will map to Character
    #[must_use]
    pub(crate) fn from_bytes(bytes: &[u8]) -> Self {
        if let Ok(s) = std::str::from_utf8(bytes) {
            if let Some(c) = s.chars().next() {
                return Self::new(Character::from(c));
            }
        }
        if bytes.is_empty() {
            Self::empty()
        } else {
            Self::new(Character::Byte(bytes[0]))
        }
    }

    /// Create a new cell from a char
    #[must_use]
    pub(crate) fn from_char(ch: char) -> Self {
        Self::new(Character::from(ch))
    }

    /// Create an empty (space) cell
    #[must_use]
    pub(crate) fn empty() -> Self {
        Self::from_char(' ')
    }

    /// Set foreground color
    #[must_use]
    pub(crate) const fn with_fg(mut self, fg: Color) -> Self {
        self.fg = Some(fg);
        self
    }

    /// Set background color
    #[must_use]
    pub(crate) const fn with_bg(mut self, bg: Color) -> Self {
        self.bg = Some(bg);
        self
    }

    /// Set both foreground and background colors
    #[must_use]
    pub(crate) const fn with_colors(mut self, fg: Option<Color>, bg: Option<Color>) -> Self {
        self.fg = fg;
        self.bg = bg;
        self
    }

    /// Set text attributes.
    #[must_use]
    pub(crate) const fn with_attrs(mut self, attrs: CellAttrs) -> Self {
        self.attrs = attrs;
        self
    }
}

impl Default for Cell {
    fn default() -> Self {
        Self::empty()
    }
}

/// A single rendering layer: a grid of optional cells, `None` = transparent.
#[derive(Debug, Clone)]
pub(crate) struct Layer {
    cells: RowGrid<Option<Cell>>,
    dirty: Vec<ColSpan>,
    occupied: Vec<ColSpan>,
    shifts: Vec<RowShift>,
    any_dirty: bool,
    rows: usize,
    cols: usize,
}

impl Layer {
    #[must_use]
    pub(crate) fn new(rows: usize, cols: usize) -> Self {
        Self {
            cells: RowGrid::new(rows, cols, None),
            dirty: vec![ColSpan::full(cols); rows],
            occupied: vec![ColSpan::EMPTY; rows],
            shifts: Vec::new(),
            any_dirty: true,
            rows,
            cols,
        }
    }

    #[must_use]
    const fn is_dirty(&self) -> bool {
        self.any_dirty || !self.shifts.is_empty()
    }

    fn mark_dirty(&mut self, row: usize, span: ColSpan) {
        self.dirty[row].merge(span);
        self.any_dirty = true;
    }

    fn mark_clean(&mut self) {
        if self.any_dirty {
            self.dirty.fill(ColSpan::EMPTY);
            self.any_dirty = false;
        }
        self.shifts.clear();
    }

    #[cfg(test)]
    fn mark_fully_dirty(&mut self) {
        self.dirty.fill(ColSpan::full(self.cols));
        self.any_dirty = true;
    }

    pub(crate) fn clear(&mut self) {
        for row in 0..self.rows {
            let span = std::mem::replace(&mut self.occupied[row], ColSpan::EMPTY);
            if span.is_empty() {
                continue;
            }
            self.cells.row_mut(row)[span.start..=span.end].fill(None);
            self.mark_dirty(row, span);
        }
    }

    fn row_cells(&self, row: usize) -> &[Option<Cell>] {
        self.cells.row(row)
    }

    /// Set a cell at the given position
    /// Returns false if position is out of bounds
    pub(crate) fn set_cell(&mut self, row: usize, col: usize, cell: Cell) -> bool {
        if row < self.rows && col < self.cols {
            let slot = &mut self.cells.row_mut(row)[col];
            if slot.as_ref() != Some(&cell) {
                *slot = Some(cell);
                self.dirty[row].include(col);
                self.any_dirty = true;
                self.occupied[row].include(col);
            }
            true
        } else {
            false
        }
    }

    pub(crate) fn set_cells(
        &mut self,
        row: usize,
        start: usize,
        cells: impl Iterator<Item = Cell>,
    ) {
        if row >= self.rows {
            return;
        }
        let mut changed = ColSpan::EMPTY;
        let slots = self.cells.row_mut(row);
        for (col, cell) in (start..slots.len()).zip(cells) {
            let slot = &mut slots[col];
            if slot.as_ref() != Some(&cell) {
                *slot = Some(cell);
                changed.include(col);
            }
        }
        if !changed.is_empty() {
            self.dirty[row].merge(changed);
            self.occupied[row].merge(changed);
            self.any_dirty = true;
        }
    }

    /// Set a cell to transparent at the given position
    pub(crate) fn clear_cell(&mut self, row: usize, col: usize) -> bool {
        if row < self.rows && col < self.cols {
            if self.cells.row_mut(row)[col].take().is_some() {
                self.dirty[row].include(col);
                self.any_dirty = true;
                let span = self.occupied[row];
                if col == span.start || col == span.end {
                    let cells = &self.cells.row(row)[span.start..=span.end];
                    self.occupied[row] = match (
                        cells.iter().position(Option::is_some),
                        cells.iter().rposition(Option::is_some),
                    ) {
                        (Some(first), Some(last)) => {
                            ColSpan::new(span.start + first, span.start + last)
                        }
                        _ => ColSpan::EMPTY,
                    };
                }
            }
            true
        } else {
            false
        }
    }

    /// Get a cell at the given position
    #[must_use]
    pub(crate) fn get_cell(&self, row: usize, col: usize) -> Option<&Cell> {
        if row < self.rows && col < self.cols {
            self.cells.row(row)[col].as_ref()
        } else {
            None
        }
    }

    pub(crate) fn scroll_rows(&mut self, shift: RowShift) -> bool {
        let shift = RowShift {
            cols: shift.cols.clip(self.cols),
            ..shift
        };
        if !shift.fits(self.rows, self.cols) {
            return false;
        }
        self.cells.rotate(&shift);
        shift.rotate_spans(&mut self.dirty, self.cols);
        shift.rotate_spans(&mut self.occupied, self.cols);
        self.shifts.push(shift);
        true
    }

    #[cfg(test)]
    /// Write a string of text at the given position from a string slice
    fn write_str(&mut self, row: usize, start_col: usize, text: &str) {
        for (i, ch) in text.chars().enumerate() {
            let col = start_col + i;
            if col < self.cols {
                self.set_cell(row, col, Cell::from_char(ch));
            }
        }
    }

    #[cfg(test)]
    /// Fill a row with a character
    fn fill_row(&mut self, row: usize, ch: char, fg: Option<Color>, bg: Option<Color>) {
        if row < self.rows {
            for col in 0..self.cols {
                self.set_cell(row, col, Cell::from_char(ch).with_colors(fg, bg));
            }
        }
    }

    #[cfg(test)]
    /// Fill a rectangular region with a cell
    fn fill_rect(&mut self, rect: Rect, cell: Cell) {
        for row in rect.start_row..=rect.end_row.min(self.rows.saturating_sub(1)) {
            for col in rect.start_col..=rect.end_col.min(self.cols.saturating_sub(1)) {
                self.set_cell(row, col, cell);
            }
        }
    }

    /// Resize the layer to new dimensions
    /// Content is preserved where possible
    fn resize(&mut self, new_rows: usize, new_cols: usize) {
        let mut occupied = vec![ColSpan::EMPTY; new_rows];
        for (new, old) in occupied.iter_mut().zip(&self.occupied) {
            *new = old.clip(new_cols);
        }

        self.cells = self.cells.resized(new_rows, new_cols, None);
        self.occupied = occupied;
        self.rows = new_rows;
        self.cols = new_cols;
        self.dirty = vec![ColSpan::full(new_cols); new_rows];
        self.any_dirty = true;
        self.shifts.clear();
    }

    /// Get the number of rows
    #[must_use]
    pub(crate) const fn rows(&self) -> usize {
        self.rows
    }

    /// Get the number of columns
    #[must_use]
    pub(crate) const fn cols(&self) -> usize {
        self.cols
    }
}

/// `(top, bottom, delta)`: rows `top..=bottom` moved by `delta` since the
/// previous frame, positive when content moved up.
pub(crate) type ScrollHint = (usize, usize, isize);

/// Layer compositor that manages multiple layers and composites them for rendering
pub(crate) struct LayerCompositor {
    /// Layers indexed by priority
    layers: BTreeMap<LayerPriority, Layer>,
    /// Terminal dimensions
    rows: usize,
    cols: usize,
    /// Double buffer for rendering
    buffer: DoubleBuffer,
    upper: Vec<ColSpan>,
    recompute: Vec<ColSpan>,
}

impl LayerCompositor {
    /// Create a new compositor with the given terminal dimensions
    #[must_use]
    pub(crate) fn new(rows: usize, cols: usize) -> Self {
        Self {
            layers: BTreeMap::new(),
            rows,
            cols,
            buffer: DoubleBuffer::new(rows, cols),
            upper: vec![ColSpan::EMPTY; rows],
            recompute: vec![ColSpan::EMPTY; rows],
        }
    }

    #[cfg(any(debug_assertions, test))]
    pub(crate) fn check_invariants(&self) -> Vec<String> {
        let mut out = self.buffer.check_invariants();
        if self.buffer.rows() != self.rows {
            out.push(format!(
                "compositor.rows={} != buffer.rows()={}",
                self.rows,
                self.buffer.rows()
            ));
        }
        if self.buffer.cols() != self.cols {
            out.push(format!(
                "compositor.cols={} != buffer.cols()={}",
                self.cols,
                self.buffer.cols()
            ));
        }
        out
    }

    /// Get or create a layer with the given priority
    pub(crate) fn get_layer_mut(&mut self, priority: LayerPriority) -> &mut Layer {
        self.layers
            .entry(priority)
            .or_insert_with(|| Layer::new(self.rows, self.cols))
    }

    #[cfg(test)]
    /// Get a layer by priority (read-only)
    #[must_use]
    pub(crate) fn get_layer(&self, priority: LayerPriority) -> Option<&Layer> {
        self.layers.get(&priority)
    }

    #[cfg(test)]
    /// Remove a layer
    fn remove_layer(&mut self, priority: LayerPriority) -> Option<Layer> {
        // Removing a layer may reveal content underneath.
        // For now, mark all other layers as dirty to ensure a full re-composite.

        let removed = self.layers.remove(&priority);
        if removed.is_some() {
            // Mark all remaining layers as fully dirty to ensure correct composition.
            for layer in self.layers.values_mut() {
                layer.mark_fully_dirty();
            }
        }
        removed
    }

    /// Clear a specific layer
    pub(crate) fn clear_layer(&mut self, priority: LayerPriority) {
        if let Some(layer) = self.layers.get_mut(&priority) {
            layer.clear();
        }
    }

    /// Resize all layers to new dimensions
    pub(crate) fn resize(&mut self, new_rows: usize, new_cols: usize) {
        self.rows = new_rows;
        self.cols = new_cols;
        self.buffer.resize(new_rows, new_cols);
        self.upper = vec![ColSpan::full(new_cols); new_rows];
        self.recompute = vec![ColSpan::EMPTY; new_rows];

        for layer in self.layers.values_mut() {
            layer.resize(new_rows, new_cols);
        }
    }

    /// Check if any layer has dirty rects
    #[must_use]
    fn has_dirty(&self) -> bool {
        self.layers.values().any(Layer::is_dirty)
    }

    fn composite(&mut self) {
        let Self {
            layers,
            rows,
            cols,
            buffer,
            upper,
            recompute,
        } = self;
        let (rows, cols) = (*rows, *cols);
        let Some(&base_key) = layers.keys().next() else {
            return;
        };

        let mut shifted: Option<(usize, usize)> = None;
        for (&key, layer) in layers.iter_mut() {
            for i in 0..layer.shifts.len() {
                let shift = layer.shifts[i];
                if key == base_key && shift.fits(rows, cols) {
                    buffer.rotate_rows(shift);
                    shift.rotate_spans(upper, cols);
                    shifted = Some(shifted.map_or((shift.top, shift.bottom), |(top, bottom)| {
                        (top.min(shift.top), bottom.max(shift.bottom))
                    }));
                } else {
                    for row in shift.top..=shift.bottom.min(layer.rows.saturating_sub(1)) {
                        layer.mark_dirty(row, shift.cols);
                    }
                }
            }
        }

        if let Some((top, bottom)) = shifted {
            for row in top..=bottom {
                recompute[row].merge(upper[row]);
                for layer in layers.values().skip(1) {
                    recompute[row].merge(layer.occupied[row]);
                }
            }
        }
        for layer in layers.values().filter(|l| l.any_dirty) {
            for (span, dirty) in recompute.iter_mut().zip(&layer.dirty) {
                span.merge(*dirty);
            }
        }

        let empty = Cell::empty();
        for row in 0..rows {
            let span = std::mem::replace(&mut recompute[row], ColSpan::EMPTY).clip(cols);
            if span.is_empty() {
                continue;
            }
            let mut sources = layers
                .iter()
                .rev()
                .filter(|(_, l)| l.occupied[row].intersects(span));
            let mut resolved_upper = ColSpan::EMPTY;
            match (sources.next(), sources.next()) {
                (None, _) => {
                    for col in span.start..=span.end {
                        buffer.update_cell(row, col, empty);
                    }
                }
                (Some((&key, layer)), None) => {
                    let cells = &layer.row_cells(row)[span.start..=span.end];
                    for (col, cell) in (span.start..).zip(cells) {
                        if key != base_key && cell.is_some() {
                            resolved_upper.include(col);
                        }
                        buffer.update_cell(row, col, cell.unwrap_or(empty));
                    }
                }
                (Some(_), Some(_)) => {
                    for col in span.start..=span.end {
                        let top = layers
                            .iter()
                            .rev()
                            .filter(|(_, l)| l.occupied[row].intersects(ColSpan::new(col, col)))
                            .find_map(|(&key, l)| l.row_cells(row)[col].map(|cell| (key, cell)));
                        let cell = match top {
                            Some((key, cell)) => {
                                if key != base_key {
                                    resolved_upper.include(col);
                                }
                                cell
                            }
                            None => empty,
                        };
                        buffer.update_cell(row, col, cell);
                    }
                }
            }
            if span.covers(upper[row]) {
                upper[row] = resolved_upper;
            } else {
                upper[row].merge(resolved_upper);
            }
        }

        for layer in layers.values_mut() {
            layer.mark_clean();
        }
    }

    pub(crate) fn resolved_cell(&self, row: usize, col: usize) -> Option<Cell> {
        (row < self.rows && col < self.cols).then(|| {
            self.layers
                .values()
                .rev()
                .find_map(|layer| layer.get_cell(row, col).copied())
                .unwrap_or_else(Cell::empty)
        })
    }

    #[cfg(test)]
    /// Get the composited buffer (read-only)
    /// Automatically composites if any layer is dirty
    pub(crate) fn get_composited_slice(&mut self) -> &[Cell] {
        if self.has_dirty() {
            self.composite();
        }
        self.buffer.current_slice()
    }

    /// Render the composited output, diffing against the previous frame.
    /// Scroll hints over disjoint row ranges ride the terminal's scroll region.
    ///
    /// # Errors
    /// Returns an error if the terminal backend fails to apply a scroll or write the frame.
    pub(crate) fn render_to_terminal<T: crate::term::TerminalBackend>(
        &mut self,
        term: &mut T,
        needs_clear: bool,
        scroll_hints: &[ScrollHint],
    ) -> Result<FrameStats, RiftError> {
        // Composite if needed
        if self.has_dirty() {
            self.composite();
        }

        // Force full redraw if requested
        if needs_clear {
            self.buffer.invalidate();
        } else {
            for &(top, bottom, delta) in scroll_hints {
                self.buffer.apply_scroll(term, top, bottom, delta)?;
            }
        }

        // Delegate to double buffer
        self.buffer.render_to_terminal(term)
    }

    /// Make the next flush rewrite every cell in `rect`.
    pub(crate) fn invalidate_rect(&mut self, rect: Rect) {
        self.buffer.invalidate_cells(rect, |_, _| true);
    }

    /// Whether a layer above content covers the cell.
    fn has_overlay_at(layers: &BTreeMap<LayerPriority, Layer>, row: usize, col: usize) -> bool {
        layers
            .range(LayerPriority(LayerPriority::CONTENT.0 + 1)..)
            .any(|(_, layer)| layer.get_cell(row, col).is_some())
    }

    /// Whether the last flush wrote a cell in `rect` not covered by an overlay.
    #[must_use]
    pub(crate) fn wrote_content_within(&self, rect: Rect) -> bool {
        self.buffer
            .written_cells_within(rect)
            .any(|(row, col)| !Self::has_overlay_at(&self.layers, row, col))
    }

    /// Per cell of `rect`, row-major: whether an overlay covers it.
    #[must_use]
    pub(crate) fn overlay_mask(&self, rect: Rect) -> Vec<bool> {
        (rect.start_row..=rect.end_row)
            .flat_map(|row| (rect.start_col..=rect.end_col).map(move |col| (row, col)))
            .map(|(row, col)| Self::has_overlay_at(&self.layers, row, col))
            .collect()
    }

    /// Make the next flush rewrite the cells in `rect` where `pred(row, col)`.
    pub(crate) fn invalidate_where(&mut self, rect: Rect, pred: impl FnMut(usize, usize) -> bool) {
        self.buffer.invalidate_cells(rect, pred);
    }

    /// Forces overlay-covered cells in `rect` to be rewritten; returns whether any exist.
    pub(crate) fn invalidate_overlays_within(&mut self, rect: Rect) -> bool {
        let Self { layers, buffer, .. } = self;
        buffer.invalidate_cells(rect, |row, col| Self::has_overlay_at(layers, row, col))
    }

    /// Leave the terminal cursor at `target`, or hidden when `None`.
    ///
    /// # Errors
    /// Returns an error if the terminal backend fails to move, show, or hide the cursor.
    pub(crate) fn place_cursor<T: crate::term::TerminalBackend>(
        &mut self,
        term: &mut T,
        target: Option<(usize, usize)>,
    ) -> Result<(), RiftError> {
        self.buffer.place_cursor(term, target)
    }

    /// Write bytes the compositor does not model at `at`, keeping its
    /// knowledge of the host cursor consistent.
    ///
    /// # Errors
    /// Returns an error if the terminal backend fails to hide or move the cursor or write.
    pub(crate) fn write_raw_at<T: crate::term::TerminalBackend>(
        &mut self,
        term: &mut T,
        at: (usize, usize),
        bytes: &[u8],
    ) -> Result<(), RiftError> {
        self.buffer.write_raw_at(term, at, bytes)
    }

    /// Get the number of rows
    #[must_use]
    pub(crate) const fn rows(&self) -> usize {
        self.rows
    }

    /// Get the number of columns
    #[must_use]
    pub(crate) const fn cols(&self) -> usize {
        self.cols
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
