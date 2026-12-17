//! Tests for the layer module

use super::*;
use crate::character::Character;

#[test]
fn test_layer_priority_ordering() {
    assert!(LayerPriority::CONTENT < LayerPriority::STATUS_BAR);
    assert!(LayerPriority::STATUS_BAR < LayerPriority::FLOATING_WINDOW);
    assert!(LayerPriority::FLOATING_WINDOW < LayerPriority::POPUP);
    assert!(LayerPriority::POPUP < LayerPriority::EXPLORER_DIFF);
    assert!(LayerPriority::EXPLORER_DIFF < LayerPriority::ANNOTATION_TOOLTIP);
}

#[test]
fn test_cell_creation() {
    let cell = Cell::from_char('A');
    assert_eq!(cell.content, Character::from('A'));
    assert_eq!(cell.fg, None);
    assert_eq!(cell.bg, None);
}

#[test]
fn test_cell_with_colors() {
    let cell = Cell::from_char('X')
        .with_fg(Color::Red)
        .with_bg(Color::Blue);
    assert_eq!(cell.content, Character::from('X'));
    assert_eq!(cell.fg, Some(Color::Red));
    assert_eq!(cell.bg, Some(Color::Blue));
}

#[test]
fn test_cell_empty() {
    let cell = Cell::empty();
    assert_eq!(cell.content, Character::from(' '));
}

#[test]
fn test_cell_from_char() {
    let cell = Cell::from_char('│');
    assert_eq!(cell.content, Character::from('│'));
}

#[test]
fn test_layer_creation() {
    let layer = Layer::new(10, 20);
    assert_eq!(layer.rows(), 10);
    assert_eq!(layer.cols(), 20);
    assert!(layer.is_dirty());
}

#[test]
fn test_layer_set_and_get_cell() {
    let mut layer = Layer::new(5, 5);

    // Set a cell
    assert!(layer.set_cell(2, 3, Cell::from_char('X')));

    // Get the cell back
    let cell = layer.get_cell(2, 3);
    assert!(cell.is_some());
    assert_eq!(cell.unwrap().content, Character::from('X'));

    // Out of bounds should return None
    assert!(layer.get_cell(10, 10).is_none());
}

#[test]
fn test_layer_out_of_bounds() {
    let mut layer = Layer::new(5, 5);

    // Out of bounds set should return false
    assert!(!layer.set_cell(10, 10, Cell::from_char('X')));
    assert!(!layer.set_cell(5, 3, Cell::from_char('X')));
    assert!(!layer.set_cell(3, 5, Cell::from_char('X')));
}

#[test]
fn test_layer_clear() {
    let mut layer = Layer::new(3, 3);
    layer.set_cell(1, 1, Cell::from_char('X'));

    layer.clear();

    // All cells should be None
    for r in 0..3 {
        for c in 0..3 {
            assert!(layer.get_cell(r, c).is_none());
        }
    }
}

#[test]
fn test_layer_write_bytes() {
    let mut layer = Layer::new(3, 10);
    layer.write_str(1, 2, "Hello");

    assert_eq!(layer.get_cell(1, 2).unwrap().content, Character::from('H'));
    assert_eq!(layer.get_cell(1, 3).unwrap().content, Character::from('e'));
    assert_eq!(layer.get_cell(1, 4).unwrap().content, Character::from('l'));
    assert_eq!(layer.get_cell(1, 5).unwrap().content, Character::from('l'));
    assert_eq!(layer.get_cell(1, 6).unwrap().content, Character::from('o'));
}

#[test]
fn test_layer_fill_row() {
    let mut layer = Layer::new(3, 5);
    layer.fill_row(1, '-', Some(Color::Green), None);

    for c in 0..5 {
        let cell = layer.get_cell(1, c).unwrap();
        assert_eq!(cell.content, Character::from('-'));
        assert_eq!(cell.fg, Some(Color::Green));
    }
}

#[test]
fn test_layer_resize() {
    let mut layer = Layer::new(3, 3);
    layer.set_cell(0, 0, Cell::from_char('A'));
    layer.set_cell(2, 2, Cell::from_char('B'));

    // Resize larger
    layer.resize(5, 5);
    assert_eq!(layer.rows(), 5);
    assert_eq!(layer.cols(), 5);
    assert_eq!(layer.get_cell(0, 0).unwrap().content, Character::from('A'));
    assert_eq!(layer.get_cell(2, 2).unwrap().content, Character::from('B'));

    // Resize smaller
    layer.resize(2, 2);
    assert_eq!(layer.rows(), 2);
    assert_eq!(layer.cols(), 2);
    assert_eq!(layer.get_cell(0, 0).unwrap().content, Character::from('A'));
    assert!(layer.get_cell(2, 2).is_none()); // Out of bounds now
}

#[test]
fn test_compositor_creation() {
    let compositor = LayerCompositor::new(24, 80);
    assert_eq!(compositor.rows(), 24);
    assert_eq!(compositor.cols(), 80);
}

#[test]
fn test_compositor_get_layer() {
    let mut compositor = LayerCompositor::new(10, 10);

    // Get a layer (should create it)
    let layer = compositor.get_layer_mut(LayerPriority::CONTENT);
    layer.set_cell(0, 0, Cell::from_char('X'));

    // Get the same layer again
    assert!(compositor.get_layer(LayerPriority::CONTENT).is_some());

    // Non-existent layer
    assert!(compositor.get_layer(LayerPriority::EXPLORER_DIFF).is_none());
}

#[test]
fn test_compositor_compositing_single_layer() {
    let mut compositor = LayerCompositor::new(3, 3);

    let layer = compositor.get_layer_mut(LayerPriority::CONTENT);
    layer.set_cell(0, 0, Cell::from_char('A'));
    layer.set_cell(1, 1, Cell::from_char('B'));

    let composited = compositor.get_composited_slice();
    // Flat buffer: indexing = row * cols + col
    // (0,0) = 0
    assert_eq!(composited[0].content, Character::from('A'));
    // (1,1) = 1*3 + 1 = 4
    assert_eq!(composited[4].content, Character::from('B'));
    // (2,2) = 2*3 + 2 = 8
    assert_eq!(composited[8].content, Character::from(' ')); // Empty cells are spaces
}

#[test]
fn test_compositor_layering_order() {
    let mut compositor = LayerCompositor::new(3, 3);

    // Set content layer (lower priority)
    {
        let layer = compositor.get_layer_mut(LayerPriority::CONTENT);
        layer.set_cell(1, 1, Cell::from_char('A'));
    }

    // Set floating window layer (higher priority) at same position
    {
        let layer = compositor.get_layer_mut(LayerPriority::FLOATING_WINDOW);
        layer.set_cell(1, 1, Cell::from_char('B'));
    }

    let composited = compositor.get_composited_slice();

    // Higher priority layer should win
    // (1,1) = 4
    assert_eq!(composited[4].content, Character::from('B'));
}

#[test]
fn test_compositor_transparency() {
    let mut compositor = LayerCompositor::new(3, 3);

    // Set content layer
    {
        let layer = compositor.get_layer_mut(LayerPriority::CONTENT);
        layer.set_cell(0, 0, Cell::from_char('A'));
        layer.set_cell(0, 1, Cell::from_char('B'));
        layer.set_cell(0, 2, Cell::from_char('C'));
    }

    // Set floating window layer, but only at position (0, 1)
    // Other positions are transparent (None)
    {
        let layer = compositor.get_layer_mut(LayerPriority::FLOATING_WINDOW);
        layer.set_cell(0, 1, Cell::from_char('X'));
        // (0, 0) and (0, 2) are None - transparent
    }

    let composited = compositor.get_composited_slice();

    // Position (0, 0) = 0: content layer shows through
    assert_eq!(composited[0].content, Character::from('A'));
    // Position (0, 1) = 1: floating window overrides
    assert_eq!(composited[1].content, Character::from('X'));
    // Position (0, 2) = 2: content layer shows through
    assert_eq!(composited[2].content, Character::from('C'));
}

#[test]
fn test_compositor_colors_preserved() {
    let mut compositor = LayerCompositor::new(3, 3);

    let layer = compositor.get_layer_mut(LayerPriority::CONTENT);
    layer.set_cell(
        0,
        0,
        Cell::from_char('A')
            .with_fg(Color::Red)
            .with_bg(Color::Blue),
    );

    let composited = compositor.get_composited_slice();
    assert_eq!(composited[0].fg, Some(Color::Red));
    assert_eq!(composited[0].bg, Some(Color::Blue));
}

#[test]
fn test_compositor_resize() {
    let mut compositor = LayerCompositor::new(3, 3);

    {
        let layer = compositor.get_layer_mut(LayerPriority::CONTENT);
        layer.set_cell(0, 0, Cell::from_char('A'));
    }

    compositor.resize(5, 5);

    assert_eq!(compositor.rows(), 5);
    assert_eq!(compositor.cols(), 5);

    // Content should be preserved
    let composited = compositor.get_composited_slice();
    // (0,0) = 0
    assert_eq!(composited[0].content, Character::from('A'));
}

#[test]
fn test_compositor_clear_layer() {
    let mut compositor = LayerCompositor::new(3, 3);

    {
        let layer = compositor.get_layer_mut(LayerPriority::CONTENT);
        layer.set_cell(0, 0, Cell::from_char('A'));
    }

    compositor.clear_layer(LayerPriority::CONTENT);

    // Layer should now be transparent
    let layer = compositor.get_layer(LayerPriority::CONTENT).unwrap();
    assert!(layer.get_cell(0, 0).is_none());
}

#[test]
fn test_compositor_remove_layer() {
    let mut compositor = LayerCompositor::new(3, 3);

    compositor.get_layer_mut(LayerPriority::EXPLORER_DIFF);
    assert!(compositor.get_layer(LayerPriority::EXPLORER_DIFF).is_some());

    compositor.remove_layer(LayerPriority::EXPLORER_DIFF);
    assert!(compositor.get_layer(LayerPriority::EXPLORER_DIFF).is_none());
}

#[test]
fn test_layer_dirty_tracking() {
    let mut layer = Layer::new(3, 3);
    assert!(layer.is_dirty()); // New layers are dirty

    layer.mark_clean();
    assert!(!layer.is_dirty());

    layer.set_cell(0, 0, Cell::from_char('X'));
    assert!(layer.is_dirty()); // Modified = dirty
}

#[test]
fn test_compositor_multiple_layers() {
    let mut compositor = LayerCompositor::new(5, 10);

    // Content layer: fill with dots
    {
        let layer = compositor.get_layer_mut(LayerPriority::CONTENT);
        for r in 0..5 {
            for c in 0..10 {
                layer.set_cell(r, c, Cell::from_char('.'));
            }
        }
    }

    // Status bar layer: bottom row
    {
        let layer = compositor.get_layer_mut(LayerPriority::STATUS_BAR);
        layer.fill_row(4, '-', Some(Color::Green), None);
    }

    // Floating window: center box
    {
        let layer = compositor.get_layer_mut(LayerPriority::FLOATING_WINDOW);
        layer.set_cell(2, 4, Cell::from_char('['));
        layer.set_cell(2, 5, Cell::from_char('O'));
        layer.set_cell(2, 6, Cell::from_char('K'));
        layer.set_cell(2, 7, Cell::from_char(']'));
    }

    let composited = compositor.get_composited_slice();

    // Content shows through where no higher layer
    // (0,0) = 0
    assert_eq!(composited[0].content, Character::from('.'));

    // Status bar overrides content
    // (4,0) = 4*10 + 0 = 40
    assert_eq!(composited[40].content, Character::from('-'));
    assert_eq!(composited[40].fg, Some(Color::Green));

    // Floating window overrides content
    // (2,4) = 2*10 + 4 = 24
    assert_eq!(composited[24].content, Character::from('['));
    assert_eq!(composited[25].content, Character::from('O'));
    assert_eq!(composited[26].content, Character::from('K'));
    assert_eq!(composited[27].content, Character::from(']'));

    // Content still visible around floating window
    // (2,3) = 23
    assert_eq!(composited[23].content, Character::from('.'));
    // (2,8) = 28
    assert_eq!(composited[28].content, Character::from('.'));
}

#[test]
fn test_layer_set_cell_dirty_optimization() {
    let mut layer = Layer::new(5, 5);
    layer.mark_clean();
    assert!(!layer.is_dirty());

    // Set same value -> should not be dirty
    layer.set_cell(0, 0, Cell::empty()); // Default is None

    // Reset to known state
    layer.set_cell(0, 0, Cell::from_char('A'));
    layer.mark_clean();

    // Set same value
    layer.set_cell(0, 0, Cell::from_char('A'));
    assert!(
        !layer.is_dirty(),
        "Setting same value should not mark dirty"
    );

    // Set different value
    layer.set_cell(0, 0, Cell::from_char('B'));
    assert!(
        layer.is_dirty(),
        "Setting different value should mark dirty"
    );
}

#[test]
fn test_compositor_dirty_rect_optimization() {
    let mut compositor = LayerCompositor::new(5, 5);

    // Setup initial state
    {
        let layer = compositor.get_layer_mut(LayerPriority::CONTENT);
        layer.fill_rect(Rect::new(0, 0, 4, 4), Cell::from_char('.'));
    }
    compositor.composite(); // Clean everything
    assert!(!compositor.has_dirty());

    // Modify one cell
    {
        let layer = compositor.get_layer_mut(LayerPriority::CONTENT);
        layer.set_cell(2, 2, Cell::from_char('X'));
    }

    assert!(compositor.has_dirty());

    // Get composited - logic should only update that one cell + others should remain
    let composited = compositor.get_composited_slice();
    assert_eq!(composited[12].content, Character::from('X')); // 2*5 + 2 = 12
    assert_eq!(composited[0].content, Character::from('.')); // Should still be dot
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % n as u64).unwrap()
    }

    fn cell(&mut self) -> Cell {
        let colors = [
            None,
            Some(Color::Red),
            Some(Color::Blue),
            Some(Color::Rgb { r: 1, g: 2, b: 3 }),
        ];
        let ch = char::from(b'a' + u8::try_from(self.below(26)).unwrap());
        let attrs = if self.below(4) == 0 {
            CellAttrs::BOLD
        } else {
            CellAttrs::default()
        };
        Cell::from_char(ch)
            .with_colors(colors[self.below(4)], colors[self.below(4)])
            .with_attrs(attrs)
    }

    fn shift(&mut self, rows: usize, cols: usize, full_width: bool) -> RowShift {
        let top = self.below(rows - 1);
        let bottom = top + 1 + self.below(rows - top - 1);
        let span = if full_width {
            ColSpan::full(cols)
        } else {
            let start = self.below(cols);
            ColSpan::new(start, start + self.below(cols - start))
        };
        let amount = (1 + self.below(bottom - top)).cast_signed();
        RowShift {
            top,
            bottom,
            cols: span,
            delta: if self.below(2) == 0 { amount } else { -amount },
        }
    }
}

#[test]
fn row_granular_frames_match_a_full_repaint_under_random_layer_edits() {
    use crate::screen_buffer::DoubleBuffer;
    use crate::test_utils::VtScreen;

    let overlays = [
        LayerPriority::STATUS_BAR,
        LayerPriority::FLOATING_WINDOW,
        LayerPriority::NOTIFICATION,
        LayerPriority::CURSOR,
    ];
    for seed in 1..=40u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let (mut rows, mut cols) = (10, 14);
        let mut compositor = LayerCompositor::new(rows, cols);
        let mut screen = VtScreen::new(rows, cols);
        for r in 0..rows {
            for c in 0..cols {
                let cell = rng.cell();
                compositor
                    .get_layer_mut(LayerPriority::CONTENT)
                    .set_cell(r, c, cell);
            }
        }
        for step in 0..150 {
            let mut hints = Vec::new();
            let mut needs_clear = false;
            for _ in 0..=rng.below(3) {
                match rng.below(12) {
                    0..=2 => {
                        let priority = if rng.below(2) == 0 {
                            LayerPriority::CONTENT
                        } else {
                            overlays[rng.below(overlays.len())]
                        };
                        let (r, c, cell) = (rng.below(rows), rng.below(cols), rng.cell());
                        compositor.get_layer_mut(priority).set_cell(r, c, cell);
                    }
                    3 => {
                        let priority = overlays[rng.below(overlays.len())];
                        let (r, c) = (rng.below(rows), rng.below(cols));
                        compositor.get_layer_mut(priority).clear_cell(r, c);
                    }
                    4 => compositor.clear_layer(overlays[rng.below(overlays.len())]),
                    5 => {
                        let (top, left) = (rng.below(rows), rng.below(cols));
                        let (bottom, right) =
                            (top + rng.below(rows - top), left + rng.below(cols - left));
                        let cell = rng.cell();
                        compositor
                            .get_layer_mut(LayerPriority::FLOATING_WINDOW)
                            .fill_rect(Rect::new(top, left, bottom, right), cell);
                    }
                    6..=8 => {
                        let full_width = rng.below(3) != 0;
                        let shift = rng.shift(rows, cols, full_width);
                        let layer = compositor.get_layer_mut(LayerPriority::CONTENT);
                        assert!(layer.scroll_rows(shift));
                        for row in shift.exposed() {
                            for col in shift.cols.start..=shift.cols.end {
                                let cell = rng.cell();
                                compositor
                                    .get_layer_mut(LayerPriority::CONTENT)
                                    .set_cell(row, col, cell);
                            }
                        }
                        if full_width && rng.below(4) != 0 {
                            hints.push((shift.top, shift.bottom, shift.delta));
                        }
                    }
                    9 => {
                        let full_width = rng.below(2) == 0;
                        let shift = rng.shift(rows, cols, full_width);
                        let priority = overlays[rng.below(overlays.len())];
                        compositor.get_layer_mut(priority).scroll_rows(shift);
                    }
                    10 => {
                        let shift = rng.shift(rows, cols, true);
                        hints.push((shift.top, shift.bottom, shift.delta));
                    }
                    _ => {
                        rows = 4 + rng.below(10);
                        cols = 4 + rng.below(16);
                        compositor.resize(rows, cols);
                        screen.resize(rows, cols);
                        needs_clear = true;
                    }
                }
            }
            compositor
                .render_to_terminal(&mut screen, needs_clear, &hints)
                .unwrap();

            let expected: Vec<Cell> = (0..rows * cols)
                .map(|i| compositor.resolved_cell(i / cols, i % cols).unwrap())
                .collect();
            assert_eq!(
                compositor.buffer.current_slice(),
                &expected[..],
                "seed {seed} step {step}: incremental composite diverged from the layers"
            );

            let mut reference = DoubleBuffer::new(rows, cols);
            for (i, cell) in expected.iter().enumerate() {
                reference.set_cell(i / cols, i % cols, *cell);
            }
            let mut reference_screen = VtScreen::new(rows, cols);
            reference.render_to_terminal(&mut reference_screen).unwrap();
            assert_eq!(
                screen.text(),
                reference_screen.text(),
                "seed {seed} step {step}: terminal text diverged from a full repaint"
            );
            assert!(
                screen.cells == reference_screen.cells,
                "seed {seed} step {step}: terminal styles diverged from a full repaint"
            );
        }
    }
}
