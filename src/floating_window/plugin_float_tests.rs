use super::*;
use crate::layer::Layer;

fn row_text(layer: &Layer, row: usize) -> String {
    (0..layer.cols())
        .map(|c| match layer.get_cell(row, c).map(|c| c.content) {
            Some(crate::character::Character::Unicode(ch)) => ch,
            _ => '.',
        })
        .collect()
}

/// Characters `start..end` of `row` (box drawing is multi-byte).
fn span(row: &str, start: usize, end: usize) -> String {
    row.chars().skip(start).take(end - start).collect()
}

fn spec(lines: &[&str]) -> FloatSpec {
    FloatSpec {
        title: String::new(),
        lines: lines.iter().map(|&line| line.to_owned()).collect(),
        row: None,
        col: None,
        width: None,
        height: None,
        focus: true,
    }
}

fn drawn(stack: &mut FloatStack, rows: usize, cols: usize) -> Layer {
    let mut layer = Layer::new(rows, cols);
    stack.render_into(&mut layer, None, None);
    layer
}

#[test]
fn a_placed_float_draws_at_its_cell_with_its_size() {
    let mut stack = FloatStack::default();
    stack.open(
        1,
        FloatSpec {
            row: Some(2),
            col: Some(5),
            width: Some(8),
            height: Some(4),
            ..spec(&["hello"])
        },
    );
    let layer = drawn(&mut stack, 20, 40);
    assert_eq!(span(&row_text(&layer, 2), 5, 13), "╭──────╮");
    assert_eq!(span(&row_text(&layer, 3), 5, 13), "│hello │");
    assert_eq!(span(&row_text(&layer, 5), 5, 13), "╰──────╯");
    assert_eq!(row_text(&layer, 6), ".".repeat(40));
}

#[test]
fn an_unplaced_float_is_centered_and_fits_its_lines() {
    let mut stack = FloatStack::default();
    stack.open(1, spec(&["abcd"]));
    let layer = drawn(&mut stack, 21, 40);
    // 20 rows above the status line, 3 rows tall: top row 8. 6 wide: col 17.
    assert_eq!(span(&row_text(&layer, 8), 17, 23), "╭────╮");
    assert_eq!(span(&row_text(&layer, 9), 17, 23), "│abcd│");
}

#[test]
fn floats_stay_on_screen_and_above_the_status_line() {
    let mut stack = FloatStack::default();
    stack.open(
        1,
        FloatSpec {
            row: Some(500),
            col: Some(500),
            width: Some(500),
            height: Some(4),
            ..spec(&["x"])
        },
    );
    let layer = drawn(&mut stack, 10, 20);
    assert_eq!(row_text(&layer, 5), format!("╭{}╮", "─".repeat(18)));
    assert_eq!(row_text(&layer, 8), format!("╰{}╯", "─".repeat(18)));
    assert_eq!(
        row_text(&layer, 9),
        ".".repeat(20),
        "status line stays clear"
    );
}

#[test]
fn newer_floats_cover_older_ones_and_take_keys() {
    let mut stack = FloatStack::default();
    let at = |lines: &[&str], focus| FloatSpec {
        row: Some(0),
        col: Some(0),
        focus,
        ..spec(lines)
    };
    stack.open(1, at(&["older"], true));
    stack.open(2, at(&["newer"], true));
    stack.open(3, at(&["hud"], false));
    let layer = drawn(&mut stack, 10, 20);
    assert!(row_text(&layer, 1).starts_with("│hud│"));
    assert_eq!(
        stack.focused(),
        Some(2),
        "a float without focus never takes keys"
    );

    stack.close(2);
    assert_eq!(stack.focused(), Some(1));
    stack.open(1, at(&["moved"], false));
    assert_eq!(stack.focused(), None);
}

#[test]
fn a_short_float_scrolls_and_counts_its_lines() {
    let mut stack = FloatStack::default();
    stack.open(
        1,
        FloatSpec {
            title: "Log".into(),
            row: Some(0),
            col: Some(0),
            width: Some(16),
            height: Some(4),
            ..spec(&["a", "b", "c", "d"])
        },
    );
    let layer = drawn(&mut stack, 10, 20);
    assert!(row_text(&layer, 0).contains(" Log [2/4] "));
    stack.scroll(1, 10);
    let layer = drawn(&mut stack, 10, 20);
    assert!(row_text(&layer, 0).contains(" Log [4/4] "));
    assert!(row_text(&layer, 1).starts_with("│c"));
}

#[test]
fn closing_the_last_float_paints_once_more_to_clear_it() {
    let mut stack = FloatStack::default();
    assert!(!stack.needs_paint());
    stack.open(1, spec(&["x"]));
    drawn(&mut stack, 10, 20);
    assert!(stack.close(1));
    assert!(stack.needs_paint(), "the closed float must be erased");
    let layer = drawn(&mut stack, 10, 20);
    assert!((0..10).all(|row| row_text(&layer, row) == ".".repeat(20)));
    assert!(!stack.needs_paint());
    assert!(!stack.close(1));
}
