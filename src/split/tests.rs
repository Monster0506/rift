use super::{cells_to_f64, SplitDirection, SplitTree};
use crate::split::layout::WindowLayout;
use crate::split::navigation::Direction;

mod motion {
    use crate::motion::{Frame, InputPace, MotionSettings};
    use crate::split::layout::{node_layouts, SplitMotion};
    use crate::split::tree::{SplitDirection, SplitNode};
    use crate::split::window::WindowId;
    use std::time::Duration;

    const MS: Duration = Duration::from_millis(100);

    fn settings() -> MotionSettings {
        MotionSettings {
            split: 100,
            window: 100,
            ..MotionSettings::default()
        }
    }

    fn frame(now: crate::time::Instant) -> Frame {
        Frame::new(now, &InputPace::default())
    }

    fn leaf(id: u64) -> SplitNode {
        SplitNode::Leaf(WindowId::new(id))
    }

    fn vsplit(ratio: f64, first: SplitNode, second: SplitNode) -> SplitNode {
        SplitNode::Split {
            direction: SplitDirection::Vertical,
            ratio,
            first: Box::new(first),
            second: Box::new(second),
        }
    }

    fn widths(root: &SplitNode) -> Vec<(WindowId, usize)> {
        node_layouts(root, 24, 101)
            .into_iter()
            .map(|l| (l.window_id, l.cols))
            .collect()
    }

    #[test]
    fn resizing_moves_the_divider_over_time_and_lands_exactly() {
        let now = crate::time::Instant::now();
        let mut motion = SplitMotion::default();
        let before = vsplit(0.5, leaf(1), leaf(2));
        assert!(motion
            .frame_root(&before, &frame(now), &settings())
            .is_none());

        let after = vsplit(0.8, leaf(1), leaf(2));
        let first = frame(now);
        let shown = motion.frame_root(&after, &first, &settings()).unwrap();
        let (_, width) = widths(&shown)[0];
        assert!(
            width > 50 && width < 80,
            "input frame moves part way: {width}"
        );
        assert!(first.wake().is_some());

        let done = frame(now + MS);
        assert!(motion.frame_root(&after, &done, &settings()).is_none());
        assert_eq!(done.wake(), None);
    }

    #[test]
    fn an_opened_window_grows_from_the_edge() {
        let now = crate::time::Instant::now();
        let mut motion = SplitMotion::default();
        let before = vsplit(0.5, leaf(1), leaf(2));
        motion.frame_root(&before, &frame(now), &settings());

        let after = vsplit(0.5, vsplit(0.5, leaf(1), leaf(3)), leaf(2));
        let shown = motion.frame_root(&after, &frame(now), &settings()).unwrap();
        let shown_widths = widths(&shown);
        let final_widths = widths(&after);
        assert_eq!(shown_widths.len(), 3);
        let grown =
            |w: &[(WindowId, usize)]| w.iter().find(|(id, _)| *id == WindowId::new(3)).unwrap().1;
        assert!(grown(&shown_widths) < grown(&final_widths));
        assert_eq!(
            shown_widths.last(),
            final_widths.last(),
            "untouched window stays put"
        );
    }

    #[test]
    fn a_closed_window_shrinks_away_then_disappears() {
        let now = crate::time::Instant::now();
        let mut motion = SplitMotion::default();
        let before = vsplit(0.5, vsplit(0.5, leaf(1), leaf(3)), leaf(2));
        motion.frame_root(&before, &frame(now), &settings());

        let after = vsplit(0.5, leaf(1), leaf(2));
        let shown = motion.frame_root(&after, &frame(now), &settings()).unwrap();
        assert!(
            widths(&shown).iter().any(|(id, _)| *id == WindowId::new(3)),
            "the closing area still shows"
        );
        assert!(motion
            .frame_root(&after, &frame(now + MS), &settings())
            .is_none());
    }

    #[test]
    fn unrelated_layouts_and_disabled_motion_snap() {
        let now = crate::time::Instant::now();
        let mut motion = SplitMotion::default();
        motion.frame_root(&vsplit(0.5, leaf(1), leaf(2)), &frame(now), &settings());
        let rotated = SplitNode::Split {
            direction: SplitDirection::Horizontal,
            ratio: 0.5,
            first: Box::new(leaf(4)),
            second: Box::new(leaf(5)),
        };
        assert!(motion
            .frame_root(&rotated, &frame(now), &settings())
            .is_none());

        let mut pace = InputPace::default();
        pace.note(now);
        pace.note(now);
        let off = Frame::new(now, &pace);
        assert!(motion
            .frame_root(&vsplit(0.2, leaf(4), leaf(5)), &off, &settings())
            .is_none());
    }

    #[test]
    fn closing_down_to_one_window_shrinks_the_closed_one_away() {
        let now = crate::time::Instant::now();
        let mut motion = SplitMotion::default();
        motion.frame_root(&vsplit(0.5, leaf(1), leaf(2)), &frame(now), &settings());
        let shown = motion
            .frame_root(&leaf(1), &frame(now), &settings())
            .expect("the close animates");
        let widths = widths(&shown);
        assert_eq!(widths.len(), 2, "the closing area still shows");
        assert!(widths[0].1 > 50, "the kept window grows: {widths:?}");
        assert!(motion
            .frame_root(&leaf(1), &frame(now + MS), &settings())
            .is_none());
    }
}

// --- Tree construction & manipulation ---

#[test]
fn single_window_tree() {
    let tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    assert_eq!(tree.window_count(), 1);
    assert_eq!(
        tree.focused_window().document_id,
        crate::document::DocumentId::new(1)
    );
}

#[test]
fn split_horizontal_creates_two_windows() {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let focused = tree.focused_window_id();
    let new_id = tree
        .split(
            SplitDirection::Horizontal,
            focused,
            crate::document::DocumentId::new(1),
            12,
            80,
        )
        .unwrap();

    assert_eq!(tree.window_count(), 2);
    assert!(tree.get_window(focused).is_some());
    assert!(tree.get_window(new_id).is_some());
}

#[test]
fn split_vertical_creates_two_windows() {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let focused = tree.focused_window_id();
    let new_id = tree
        .split(
            SplitDirection::Vertical,
            focused,
            crate::document::DocumentId::new(2),
            24,
            40,
        )
        .unwrap();

    assert_eq!(tree.window_count(), 2);
    assert_eq!(
        tree.get_window(new_id).unwrap().document_id,
        crate::document::DocumentId::new(2)
    );
}

#[test]
fn split_invalid_target_does_not_leak_window() {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let bogus_id = crate::split::window::WindowId::new(999);

    assert_eq!(
        tree.split(
            SplitDirection::Horizontal,
            bogus_id,
            crate::document::DocumentId::new(1),
            12,
            80
        ),
        None
    );

    assert_eq!(tree.window_count(), 1);
    assert!(!tree.all_window_ids().contains(&bogus_id));
}

#[test]
fn split_three_windows() {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    let w2 = tree
        .split(
            SplitDirection::Horizontal,
            w1,
            crate::document::DocumentId::new(1),
            12,
            80,
        )
        .unwrap();
    let w3 = tree
        .split(
            SplitDirection::Vertical,
            w2,
            crate::document::DocumentId::new(2),
            12,
            40,
        )
        .unwrap();

    assert_eq!(tree.window_count(), 3);
    assert!(tree.get_window(w1).is_some());
    assert!(tree.get_window(w2).is_some());
    assert!(tree.get_window(w3).is_some());
}

#[test]
fn close_window_reduces_count() {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    let w2 = tree
        .split(
            SplitDirection::Horizontal,
            w1,
            crate::document::DocumentId::new(1),
            12,
            80,
        )
        .unwrap();

    assert_eq!(tree.window_count(), 2);
    assert!(tree.close_window(w2));
    assert_eq!(tree.window_count(), 1);
}

#[test]
fn close_last_window_returns_false() {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    assert!(!tree.close_window(w1));
    assert_eq!(tree.window_count(), 1);
}

#[test]
fn close_focused_window_moves_focus() {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    let _w2 = tree
        .split(
            SplitDirection::Horizontal,
            w1,
            crate::document::DocumentId::new(1),
            12,
            80,
        )
        .unwrap();

    tree.set_focus(w1);
    assert!(tree.close_window(w1));
    assert_ne!(tree.focused_window_id(), w1);
    assert_eq!(tree.window_count(), 1);
}

#[test]
fn close_middle_window_in_three() {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    let w2 = tree
        .split(
            SplitDirection::Horizontal,
            w1,
            crate::document::DocumentId::new(1),
            12,
            80,
        )
        .unwrap();
    let w3 = tree
        .split(
            SplitDirection::Horizontal,
            w2,
            crate::document::DocumentId::new(1),
            6,
            80,
        )
        .unwrap();

    assert_eq!(tree.window_count(), 3);
    assert!(tree.close_window(w2));
    assert_eq!(tree.window_count(), 2);
    assert!(tree.get_window(w1).is_some());
    assert!(tree.get_window(w3).is_some());
}

#[test]
fn close_focused_window_focuses_sibling_not_arbitrary_window() {
    // Closing w1 should promote its sibling subtree, whose first leaf is w2.
    // Many other windows exist so an arbitrary HashMap pick is unlikely to match.
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    let w2 = tree
        .split(
            SplitDirection::Horizontal,
            w1,
            crate::document::DocumentId::new(2),
            3,
            80,
        )
        .unwrap();
    let w3 = tree
        .split(
            SplitDirection::Horizontal,
            w2,
            crate::document::DocumentId::new(3),
            3,
            80,
        )
        .unwrap();
    let w4 = tree
        .split(
            SplitDirection::Horizontal,
            w3,
            crate::document::DocumentId::new(4),
            3,
            80,
        )
        .unwrap();
    let w5 = tree
        .split(
            SplitDirection::Horizontal,
            w4,
            crate::document::DocumentId::new(5),
            3,
            80,
        )
        .unwrap();
    let w6 = tree
        .split(
            SplitDirection::Horizontal,
            w5,
            crate::document::DocumentId::new(6),
            3,
            80,
        )
        .unwrap();
    let w7 = tree
        .split(
            SplitDirection::Horizontal,
            w6,
            crate::document::DocumentId::new(7),
            3,
            80,
        )
        .unwrap();
    let _w8 = tree
        .split(
            SplitDirection::Horizontal,
            w7,
            crate::document::DocumentId::new(8),
            3,
            80,
        )
        .unwrap();

    tree.set_focus(w1);
    assert!(tree.close_window(w1));
    assert_eq!(
        tree.focused_window_id(),
        w2,
        "focus should move to the sibling that took over w1's space"
    );
}

// --- Focus management ---

#[test]
fn set_focus_works() {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    let w2 = tree
        .split(
            SplitDirection::Horizontal,
            w1,
            crate::document::DocumentId::new(1),
            12,
            80,
        )
        .unwrap();

    assert_eq!(tree.focused_window_id(), w1);
    assert!(tree.set_focus(w2));
    assert_eq!(tree.focused_window_id(), w2);
}

#[test]
fn set_focus_invalid_id_returns_false() {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    assert!(!tree.set_focus(crate::split::window::WindowId::new(999)));
}

// --- Document queries ---

#[test]
fn windows_for_document() {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    let w2 = tree
        .split(
            SplitDirection::Horizontal,
            w1,
            crate::document::DocumentId::new(1),
            12,
            80,
        )
        .unwrap();
    let _w3 = tree
        .split(
            SplitDirection::Vertical,
            w2,
            crate::document::DocumentId::new(2),
            12,
            40,
        )
        .unwrap();

    let mut doc1_windows = tree.windows_for_document(crate::document::DocumentId::new(1));
    doc1_windows.sort();
    assert_eq!(doc1_windows.len(), 2);
    assert_eq!(
        tree.windows_for_document(crate::document::DocumentId::new(2))
            .len(),
        1
    );
    assert_eq!(
        tree.windows_for_document(crate::document::DocumentId::new(999))
            .len(),
        0
    );
}

#[test]
fn all_window_ids_returns_all() {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    let w2 = tree
        .split(
            SplitDirection::Horizontal,
            w1,
            crate::document::DocumentId::new(1),
            12,
            80,
        )
        .unwrap();
    let w3 = tree
        .split(
            SplitDirection::Vertical,
            w2,
            crate::document::DocumentId::new(2),
            12,
            40,
        )
        .unwrap();

    let mut ids = tree.all_window_ids();
    ids.sort();
    assert_eq!(ids, vec![w1, w2, w3]);
}

// --- Layout computation ---

#[test]
fn single_window_full_screen() {
    let tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let layouts = tree.compute_layout(24, 80);
    assert_eq!(layouts.len(), 1);
    assert_eq!(
        layouts[0],
        WindowLayout {
            window_id: crate::split::window::WindowId::new(1),
            row: 0,
            col: 0,
            rows: 24,
            cols: 80,
        }
    );
}

#[test]
fn two_windows_hsplit_50() {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    let w2 = tree
        .split(
            SplitDirection::Horizontal,
            w1,
            crate::document::DocumentId::new(1),
            12,
            80,
        )
        .unwrap();

    let layouts = tree.compute_layout(25, 80);
    let l1 = layouts.iter().find(|l| l.window_id == w1).unwrap();
    let l2 = layouts.iter().find(|l| l.window_id == w2).unwrap();

    assert_eq!(l1.row, 0);
    assert_eq!(l1.rows, 12);
    assert_eq!(l1.cols, 80);
    assert_eq!(l2.row, 13);
    assert_eq!(l2.rows, 12);
    assert_eq!(l2.cols, 80);
}

#[test]
fn two_windows_vsplit_50() {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    let w2 = tree
        .split(
            SplitDirection::Vertical,
            w1,
            crate::document::DocumentId::new(2),
            24,
            40,
        )
        .unwrap();

    let layouts = tree.compute_layout(24, 81);
    let l1 = layouts.iter().find(|l| l.window_id == w1).unwrap();
    let l2 = layouts.iter().find(|l| l.window_id == w2).unwrap();

    assert_eq!(l1.col, 0);
    assert_eq!(l1.cols, 40);
    assert_eq!(l1.rows, 24);
    assert_eq!(l2.col, 41);
    assert_eq!(l2.cols, 40);
    assert_eq!(l2.rows, 24);
}

#[test]
fn three_windows_nested_layout() {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    let w2 = tree
        .split(
            SplitDirection::Vertical,
            w1,
            crate::document::DocumentId::new(2),
            24,
            40,
        )
        .unwrap();
    let w3 = tree
        .split(
            SplitDirection::Horizontal,
            w2,
            crate::document::DocumentId::new(3),
            12,
            40,
        )
        .unwrap();

    let layouts = tree.compute_layout(24, 81);
    assert_eq!(layouts.len(), 3);

    let l1 = layouts.iter().find(|l| l.window_id == w1).unwrap();
    let l2 = layouts.iter().find(|l| l.window_id == w2).unwrap();
    let l3 = layouts.iter().find(|l| l.window_id == w3).unwrap();

    assert_eq!(l1.col, 0);
    assert_eq!(l1.cols, 40);
    assert_eq!(l1.rows, 24);

    assert_eq!(l2.col, 41);
    assert_eq!(l3.col, 41);
    assert_eq!(l2.cols, 40);
    assert_eq!(l3.cols, 40);
    assert!(l2.row < l3.row);
}

#[test]
fn hsplit_30_70_ratio() {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    let w2 = tree
        .split(
            SplitDirection::Horizontal,
            w1,
            crate::document::DocumentId::new(1),
            12,
            80,
        )
        .unwrap();
    let resize_layouts = tree.compute_layout(21, 80);
    tree.resize(
        tree.focused_window_id(),
        SplitDirection::Horizontal,
        -4.0,
        &resize_layouts,
    );

    let layouts = tree.compute_layout(21, 80);
    let l1 = layouts.iter().find(|l| l.window_id == w1).unwrap();
    let l2 = layouts.iter().find(|l| l.window_id == w2).unwrap();

    assert!(l1.rows < l2.rows);
    assert_eq!(l1.rows + 1 + l2.rows, 21);
}

#[test]
fn vsplit_60_40_ratio() {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    let w2 = tree
        .split(
            SplitDirection::Vertical,
            w1,
            crate::document::DocumentId::new(2),
            24,
            40,
        )
        .unwrap();
    let resize_layouts = tree.compute_layout(24, 81);
    tree.resize(
        tree.focused_window_id(),
        SplitDirection::Vertical,
        8.0,
        &resize_layouts,
    );

    let layouts = tree.compute_layout(24, 81);
    let l1 = layouts.iter().find(|l| l.window_id == w1).unwrap();
    let l2 = layouts.iter().find(|l| l.window_id == w2).unwrap();

    assert!(l1.cols > l2.cols);
    assert_eq!(l1.cols + 1 + l2.cols, 81);
}

#[test]
fn layout_enforces_minimum_rows() {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    let w2 = tree
        .split(
            SplitDirection::Horizontal,
            w1,
            crate::document::DocumentId::new(1),
            12,
            80,
        )
        .unwrap();
    let resize_layouts = tree.compute_layout(9, 80);
    tree.resize(
        tree.focused_window_id(),
        SplitDirection::Horizontal,
        10.0,
        &resize_layouts,
    );

    let layouts = tree.compute_layout(9, 80);
    let l1 = layouts.iter().find(|l| l.window_id == w1).unwrap();
    let l2 = layouts.iter().find(|l| l.window_id == w2).unwrap();

    assert!(l1.rows >= 3);
    assert!(l2.rows >= 3);
}

#[test]
fn layout_enforces_minimum_cols() {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    let w2 = tree
        .split(
            SplitDirection::Vertical,
            w1,
            crate::document::DocumentId::new(2),
            24,
            40,
        )
        .unwrap();
    let resize_layouts = tree.compute_layout(24, 25);
    tree.resize(
        tree.focused_window_id(),
        SplitDirection::Vertical,
        10.0,
        &resize_layouts,
    );

    let layouts = tree.compute_layout(24, 25);
    let l1 = layouts.iter().find(|l| l.window_id == w1).unwrap();
    let l2 = layouts.iter().find(|l| l.window_id == w2).unwrap();

    assert!(l1.cols >= 10);
    assert!(l2.cols >= 10);
}

#[test]
fn layout_no_degenerate_pane_when_available_below_two_min() {
    use crate::split::layout::{MIN_WINDOW_COLS, MIN_WINDOW_ROWS};

    let mut htree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let hw1 = htree.focused_window_id();
    let hw2 = htree
        .split(
            SplitDirection::Horizontal,
            hw1,
            crate::document::DocumentId::new(1),
            12,
            80,
        )
        .unwrap();

    let total_rows = 2 * MIN_WINDOW_ROWS - 1;
    let h_layouts = htree.compute_layout(total_rows, 80);
    let hl1 = h_layouts.iter().find(|l| l.window_id == hw1).unwrap();
    let hl2 = h_layouts.iter().find(|l| l.window_id == hw2).unwrap();
    let available_rows = total_rows.saturating_sub(1);
    let row_floor = MIN_WINDOW_ROWS.min(available_rows / 2);
    assert!(hl1.rows >= row_floor, "hl1.rows={}", hl1.rows);
    assert!(hl2.rows >= row_floor, "hl2.rows={}", hl2.rows);

    let mut vtree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let vw1 = vtree.focused_window_id();
    let vw2 = vtree
        .split(
            SplitDirection::Vertical,
            vw1,
            crate::document::DocumentId::new(2),
            24,
            40,
        )
        .unwrap();

    let total_cols = 2 * MIN_WINDOW_COLS - 1;
    let v_layouts = vtree.compute_layout(24, total_cols);
    let vl1 = v_layouts.iter().find(|l| l.window_id == vw1).unwrap();
    let vl2 = v_layouts.iter().find(|l| l.window_id == vw2).unwrap();
    let available_cols = total_cols.saturating_sub(1);
    let col_floor = MIN_WINDOW_COLS.min(available_cols / 2);
    assert!(vl1.cols >= col_floor, "vl1.cols={}", vl1.cols);
    assert!(vl2.cols >= col_floor, "vl2.cols={}", vl2.cols);
}

#[test]
fn layout_rows_cols_sum_to_total() {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    let w2 = tree
        .split(
            SplitDirection::Horizontal,
            w1,
            crate::document::DocumentId::new(1),
            12,
            80,
        )
        .unwrap();

    for total_rows in [7, 11, 25, 50] {
        let layouts = tree.compute_layout(total_rows, 80);
        let l1 = layouts.iter().find(|l| l.window_id == w1).unwrap();
        let l2 = layouts.iter().find(|l| l.window_id == w2).unwrap();
        assert_eq!(l1.rows + 1 + l2.rows, total_rows);
    }
}

// --- Navigation ---

#[test]
fn navigate_hsplit_up_down() {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    let w2 = tree
        .split(
            SplitDirection::Horizontal,
            w1,
            crate::document::DocumentId::new(1),
            12,
            80,
        )
        .unwrap();

    let layouts = tree.compute_layout(25, 80);

    tree.set_focus(w1);
    assert_eq!(tree.navigate(Direction::Down, &layouts), Some(w2));
    assert_eq!(tree.navigate(Direction::Left, &layouts), None);
    assert_eq!(tree.navigate(Direction::Right, &layouts), None);

    tree.set_focus(w2);
    assert_eq!(tree.navigate(Direction::Up, &layouts), Some(w1));
    assert_eq!(tree.navigate(Direction::Down, &layouts), None);
}

#[test]
fn navigate_vsplit_left_right() {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    let w2 = tree
        .split(
            SplitDirection::Vertical,
            w1,
            crate::document::DocumentId::new(2),
            24,
            40,
        )
        .unwrap();

    let layouts = tree.compute_layout(24, 81);

    tree.set_focus(w1);
    assert_eq!(tree.navigate(Direction::Right, &layouts), Some(w2));
    assert_eq!(tree.navigate(Direction::Up, &layouts), None);
    assert_eq!(tree.navigate(Direction::Down, &layouts), None);

    tree.set_focus(w2);
    assert_eq!(tree.navigate(Direction::Left, &layouts), Some(w1));
    assert_eq!(tree.navigate(Direction::Right, &layouts), None);
}

#[test]
fn navigate_four_windows() {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    let w_bottom = tree
        .split(
            SplitDirection::Horizontal,
            w1,
            crate::document::DocumentId::new(1),
            12,
            80,
        )
        .unwrap();
    let w2 = tree
        .split(
            SplitDirection::Vertical,
            w1,
            crate::document::DocumentId::new(1),
            12,
            40,
        )
        .unwrap();
    let w4 = tree
        .split(
            SplitDirection::Vertical,
            w_bottom,
            crate::document::DocumentId::new(1),
            12,
            40,
        )
        .unwrap();

    let layouts = tree.compute_layout(25, 81);

    tree.set_focus(w1);
    assert_eq!(tree.navigate(Direction::Right, &layouts), Some(w2));
    assert_eq!(tree.navigate(Direction::Down, &layouts), Some(w_bottom));
    assert_eq!(tree.navigate(Direction::Left, &layouts), None);
    assert_eq!(tree.navigate(Direction::Up, &layouts), None);

    tree.set_focus(w2);
    assert_eq!(tree.navigate(Direction::Left, &layouts), Some(w1));
    assert_eq!(tree.navigate(Direction::Down, &layouts), Some(w4));
}

// --- Resize ---

#[test]
fn resize_hsplit() {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    let _w2 = tree
        .split(
            SplitDirection::Horizontal,
            w1,
            crate::document::DocumentId::new(1),
            12,
            80,
        )
        .unwrap();

    let layouts = tree.compute_layout(25, 80);

    tree.set_focus(w1);
    let result = tree.resize(
        tree.focused_window_id(),
        SplitDirection::Horizontal,
        2.0,
        &layouts,
    );
    assert!(result);
}

#[test]
fn resize_wrong_direction_returns_false() {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    let _w2 = tree
        .split(
            SplitDirection::Horizontal,
            w1,
            crate::document::DocumentId::new(1),
            12,
            80,
        )
        .unwrap();

    let layouts = tree.compute_layout(25, 80);

    tree.set_focus(w1);
    let result = tree.resize(
        tree.focused_window_id(),
        SplitDirection::Vertical,
        2.0,
        &layouts,
    );
    assert!(!result);
}

#[test]
fn navigate_l_shaped_layout() {
    // w1 spans full width on top, w2 and w3 split the bottom
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    let w_bottom = tree
        .split(
            SplitDirection::Horizontal,
            w1,
            crate::document::DocumentId::new(1),
            12,
            80,
        )
        .unwrap();
    let w3 = tree
        .split(
            SplitDirection::Vertical,
            w_bottom,
            crate::document::DocumentId::new(1),
            12,
            40,
        )
        .unwrap();

    let layouts = tree.compute_layout(25, 81);

    tree.set_focus(w1);
    assert_eq!(tree.navigate(Direction::Down, &layouts), Some(w_bottom));
    assert_eq!(tree.navigate(Direction::Left, &layouts), None);
    assert_eq!(tree.navigate(Direction::Right, &layouts), None);

    tree.set_focus(w_bottom);
    assert_eq!(tree.navigate(Direction::Up, &layouts), Some(w1));
    assert_eq!(tree.navigate(Direction::Right, &layouts), Some(w3));

    tree.set_focus(w3);
    assert_eq!(tree.navigate(Direction::Up, &layouts), Some(w1));
    assert_eq!(tree.navigate(Direction::Left, &layouts), Some(w_bottom));
}

#[test]
fn resize_changes_ratio() {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    let w2 = tree
        .split(
            SplitDirection::Horizontal,
            w1,
            crate::document::DocumentId::new(1),
            12,
            80,
        )
        .unwrap();

    let before = tree.compute_layout(25, 80);
    let l1_before = before.iter().find(|l| l.window_id == w1).unwrap().rows;

    tree.set_focus(w1);
    tree.resize(
        tree.focused_window_id(),
        SplitDirection::Horizontal,
        2.0,
        &before,
    );

    let after = tree.compute_layout(25, 80);
    let l1_after = after.iter().find(|l| l.window_id == w1).unwrap().rows;
    let l2_after = after.iter().find(|l| l.window_id == w2).unwrap().rows;

    assert!(l1_after > l1_before);
    assert_eq!(l1_after + 1 + l2_after, 25);
}

#[test]
fn resize_clamps_at_bounds() {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    let _w2 = tree
        .split(
            SplitDirection::Horizontal,
            w1,
            crate::document::DocumentId::new(1),
            12,
            80,
        )
        .unwrap();

    tree.set_focus(w1);
    let resize_layouts = tree.compute_layout(25, 80);
    for _ in 0..20 {
        tree.resize(
            tree.focused_window_id(),
            SplitDirection::Horizontal,
            2.0,
            &resize_layouts,
        );
    }

    let layouts = tree.compute_layout(25, 80);
    let l1 = layouts.iter().find(|l| l.window_id == w1).unwrap();
    let l2 = layouts.iter().find(|l| l.window_id != w1).unwrap();

    assert!(l1.rows >= 3);
    assert!(l2.rows >= 3);
}

// --- Previous window tracking ---

#[test]
fn set_focus_tracks_previous() {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    let w2 = tree
        .split(
            SplitDirection::Horizontal,
            w1,
            crate::document::DocumentId::new(2),
            12,
            80,
        )
        .unwrap();

    assert!(tree.set_focus(w2));
    assert_eq!(tree.previous_window, Some(w1));
    assert_eq!(tree.focused_window_id(), w2);
}

#[test]
fn focus_previous_toggles() {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    let w2 = tree
        .split(
            SplitDirection::Horizontal,
            w1,
            crate::document::DocumentId::new(2),
            12,
            80,
        )
        .unwrap();

    tree.set_focus(w2);
    assert_eq!(tree.focus_previous(), Some(w1));
    assert_eq!(tree.focused_window_id(), w1);

    // Next call goes back to w2
    assert_eq!(tree.focus_previous(), Some(w2));
    assert_eq!(tree.focused_window_id(), w2);
}

#[test]
fn focus_previous_returns_none_when_no_history() {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    assert_eq!(tree.focus_previous(), None);
}

// --- Window exchange ---

#[test]
fn exchange_windows_moves_pane_state_and_keeps_the_focused_position() {
    use crate::document::DocumentId;
    use crate::viewport::ScrollPosition;

    let [first, second] = [1, 2].map(DocumentId::new);
    let mut tree = SplitTree::new(first, 24, 80);
    let w1 = tree.focused_window_id();
    let w2 = tree
        .split(SplitDirection::Horizontal, w1, second, 12, 80)
        .unwrap();
    tree.set_focus(w2);
    let scroll = ScrollPosition {
        top_line: 3,
        top_visual_row: 7,
        left_col: 2,
    };
    let window = tree.get_window_mut(w2).unwrap();
    window.saved_cursor = Some(14);
    window.viewport.set_scroll_position(scroll);

    let before = tree.compute_layout(24, 80);
    assert!(tree.exchange_windows(w1, w2));
    let after = tree.compute_layout(24, 80);

    assert_eq!((after[0].window_id, after[1].window_id), (w2, w1));
    assert_eq!((after[0].row, after[1].row), (before[0].row, before[1].row));
    assert_eq!(tree.focused_window_id(), w1);
    assert_eq!(tree.previous_window(), Some(w2));
    assert_eq!(tree.get_window(w1).unwrap().document_id, first);
    let moved = tree.get_window(w2).unwrap();
    assert_eq!(moved.document_id, second);
    assert_eq!(moved.saved_cursor, Some(14));
    assert_eq!(moved.viewport.scroll_position(), scroll);
}

#[test]
fn exchange_windows_same_id_returns_false() {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    assert!(!tree.exchange_windows(w1, w1));
}

// --- Window move ---

#[test]
fn move_window_single_window_returns_false() {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let layouts = tree.compute_layout(24, 80);
    assert!(!tree.move_window(tree.focused_window_id(), Direction::Right, &layouts));
}

// --- no-neighbor: flip parent direction ---

#[test]
fn move_window_no_neighbor_flips_parent_direction() {
    // HSplit(w1, w2(focused)); w2 has no right neighbor.
    // ^WL should flip parent to VSplit, w2 stays second -> w2 on right.
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    let w2 = tree
        .split(
            SplitDirection::Horizontal,
            w1,
            crate::document::DocumentId::new(2),
            12,
            80,
        )
        .unwrap();

    tree.set_focus(w2);
    let layouts = tree.compute_layout(25, 80);
    assert!(tree.move_window(tree.focused_window_id(), Direction::Right, &layouts));

    assert_eq!(tree.window_count(), 2);
    assert_eq!(tree.focused_window_id(), w2);

    let new_layouts = tree.compute_layout(24, 81);
    let l1 = new_layouts.iter().find(|l| l.window_id == w1).unwrap();
    let l2 = new_layouts.iter().find(|l| l.window_id == w2).unwrap();
    assert!(
        l2.col > l1.col,
        "w2 should be to the right of w1 after flip"
    );
}

#[test]
fn move_window_no_neighbor_flip_left_swaps_children() {
    // HSplit(w1, w2(focused)); w2 has no left neighbor.
    // ^WH flips parent to VSplit, w2 should move to first (left) -> children swapped.
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    let w2 = tree
        .split(
            SplitDirection::Horizontal,
            w1,
            crate::document::DocumentId::new(2),
            12,
            80,
        )
        .unwrap();

    tree.set_focus(w2);
    let layouts = tree.compute_layout(25, 80);
    assert!(tree.move_window(tree.focused_window_id(), Direction::Left, &layouts));

    let new_layouts = tree.compute_layout(24, 81);
    let l1 = new_layouts.iter().find(|l| l.window_id == w1).unwrap();
    let l2 = new_layouts.iter().find(|l| l.window_id == w2).unwrap();
    assert!(
        l2.col < l1.col,
        "w2 should be to the left of w1 after flip+swap"
    );
}

#[test]
fn move_window_no_neighbor_preserves_ratio() {
    // Ratio should be unchanged after a direction flip.
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    let w2 = tree
        .split(
            SplitDirection::Horizontal,
            w1,
            crate::document::DocumentId::new(2),
            12,
            80,
        )
        .unwrap();
    let resize_layouts = tree.compute_layout(25, 80);
    tree.resize(
        tree.focused_window_id(),
        SplitDirection::Horizontal,
        5.0,
        &resize_layouts,
    );

    tree.set_focus(w2);
    let layouts = tree.compute_layout(25, 80);

    // Capture w2's fraction of total before move
    let l2_before = layouts.iter().find(|l| l.window_id == w2).unwrap().rows;
    let total_before = 25usize;

    tree.move_window(tree.focused_window_id(), Direction::Right, &layouts);

    let new_layouts = tree.compute_layout(24, 81);
    let l1_after = new_layouts.iter().find(|l| l.window_id == w1).unwrap().cols;
    let l2_after = new_layouts.iter().find(|l| l.window_id == w2).unwrap().cols;
    // The ratio in the tree is preserved: the second child's share should match
    // what it was before (within rounding).
    let ratio_before = cells_to_f64(l2_before) / cells_to_f64(total_before);
    let ratio_after = cells_to_f64(l2_after) / cells_to_f64(l1_after + 1 + l2_after);
    assert!(
        (ratio_before - ratio_after).abs() < 0.05,
        "ratio should be approximately preserved"
    );
}

// --- has-neighbor: re-insert adjacent ---

#[test]
fn move_window_toward_neighbor() {
    // VSplit(w1(focused), w2); w1 presses Right -> w1 lands to the right of w2.
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    let w2 = tree
        .split(
            SplitDirection::Vertical,
            w1,
            crate::document::DocumentId::new(2),
            24,
            40,
        )
        .unwrap();

    let layouts = tree.compute_layout(24, 81);
    assert!(tree.move_window(tree.focused_window_id(), Direction::Right, &layouts));

    assert_eq!(tree.window_count(), 2);
    let new_layouts = tree.compute_layout(24, 81);
    let l1 = new_layouts.iter().find(|l| l.window_id == w1).unwrap();
    let l2 = new_layouts.iter().find(|l| l.window_id == w2).unwrap();
    assert!(l1.col > l2.col, "w1 should now be to the right of w2");
}

#[test]
fn move_window_preserves_size_when_has_neighbor() {
    // VSplit(w1=40cols, w2=40cols); move w1 right -> new VSplit(w2, w1).
    // w1 should still occupy ~40 cols (half) in the new split.
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 24, 80);
    let w1 = tree.focused_window_id();
    let _w2 = tree
        .split(
            SplitDirection::Vertical,
            w1,
            crate::document::DocumentId::new(2),
            24,
            40,
        )
        .unwrap();

    let layouts = tree.compute_layout(24, 81);
    let w1_cols_before = layouts.iter().find(|l| l.window_id == w1).unwrap().cols;

    tree.move_window(tree.focused_window_id(), Direction::Right, &layouts);

    let new_layouts = tree.compute_layout(24, 81);
    let w1_cols_after = new_layouts.iter().find(|l| l.window_id == w1).unwrap().cols;
    // Allow +/- two columns for separator and rounding.
    assert!(
        w1_cols_after.abs_diff(w1_cols_before) <= 2,
        "w1 cols before={w1_cols_before} after={w1_cols_after}"
    );
}

// Helper: build H(V(w1,w2), w3) and return (tree, w1, w2, w3).
// w1=top-left, w2=top-right, w3=full-width bottom.
fn three_window_tree() -> (
    SplitTree,
    crate::split::window::WindowId,
    crate::split::window::WindowId,
    crate::split::window::WindowId,
) {
    let mut tree = SplitTree::new(crate::document::DocumentId::new(1), 48, 80);
    let w1 = tree.focused_window_id();
    let w3 = tree
        .split(
            SplitDirection::Horizontal,
            w1,
            crate::document::DocumentId::new(3),
            24,
            80,
        )
        .unwrap(); // H(w1, w3)
    let w2 = tree
        .split(
            SplitDirection::Vertical,
            w1,
            crate::document::DocumentId::new(2),
            24,
            40,
        )
        .unwrap(); // H(V(w1,w2), w3)
    (tree, w1, w2, w3)
}

#[test]
fn demo3_left_neighbor_swap() {
    // H(V([w1],w2), w3) + Right -> H(V(w2,[w1]), w3).
    // w1 moves right: now to the right of w2. w3 unchanged at bottom.
    let (mut tree, w1, w2, w3) = three_window_tree();
    tree.set_focus(w1);
    let layouts = tree.compute_layout(48, 80);
    assert!(tree.move_window(tree.focused_window_id(), Direction::Right, &layouts));

    let nl = tree.compute_layout(48, 80);
    let l1 = nl.iter().find(|l| l.window_id == w1).unwrap();
    let l2 = nl.iter().find(|l| l.window_id == w2).unwrap();
    let l3 = nl.iter().find(|l| l.window_id == w3).unwrap();
    assert_eq!(l1.row, l2.row, "w1 and w2 still share top row");
    assert!(l1.col > l2.col, "w1 is now right of w2");
    assert!(l3.row > l1.row, "w3 still at bottom");
    assert_eq!(l3.col, 0, "w3 left edge unchanged");
}

#[test]
fn demo8_up_joins_top_row_between() {
    // H(V(w1,w2), [w3]) + Up -> V(V(w1,[w3]), w2): w3 moves up and lands
    // between w1 and w2, so all 3 end up in one row.
    let (mut tree, w1, w2, w3) = three_window_tree();
    tree.set_focus(w3);
    let layouts = tree.compute_layout(48, 80);
    assert!(tree.move_window(tree.focused_window_id(), Direction::Up, &layouts));

    let nl = tree.compute_layout(48, 80);
    let l1 = nl.iter().find(|l| l.window_id == w1).unwrap();
    let l2 = nl.iter().find(|l| l.window_id == w2).unwrap();
    let l3 = nl.iter().find(|l| l.window_id == w3).unwrap();
    assert_eq!(l1.row, l3.row, "w3 is in the same row as w1");
    assert_eq!(l1.row, l2.row, "all three share one row");
    assert!(l3.col > l1.col, "w3 is right of w1");
    assert!(l3.col < l2.col, "w3 is left of w2");
}

#[test]
fn demo16_down_moves_to_bottom_row() {
    // H(V(w1,[w2]), w3) + Down -> H(w1, V(w3,[w2])).
    // w2 (top-right) moves down; w1 expands to full top; w2 lands right of w3.
    let (mut tree, w1, w2, w3) = three_window_tree();
    tree.set_focus(w2);
    let layouts = tree.compute_layout(48, 80);
    assert!(tree.move_window(tree.focused_window_id(), Direction::Down, &layouts));

    let nl = tree.compute_layout(48, 80);
    let l1 = nl.iter().find(|l| l.window_id == w1).unwrap();
    let l2 = nl.iter().find(|l| l.window_id == w2).unwrap();
    let l3 = nl.iter().find(|l| l.window_id == w3).unwrap();
    assert!(l2.row > l1.row, "w2 is now below w1");
    assert_eq!(l2.row, l3.row, "w2 and w3 share bottom row");
    assert!(l2.col > l3.col, "w2 is right of w3");
    assert_eq!(l1.col, 0, "w1 left edge at 0");
    // w1 now spans the full top (no sibling in its row)
    assert!(l1.cols > l2.cols, "w1 is wider than w2 (w1 is full top)");
}

#[test]
fn demo17_down_moves_to_bottom_row_left() {
    // H(V([w1],w2), w3) + Down -> H(w2, V(w3,[w1])).
    // w1 (top-left) moves down; w2 expands to full top; w1 lands right of w3.
    let (mut tree, w1, w2, w3) = three_window_tree();
    tree.set_focus(w1);
    let layouts = tree.compute_layout(48, 80);
    assert!(tree.move_window(tree.focused_window_id(), Direction::Down, &layouts));

    let nl = tree.compute_layout(48, 80);
    let l1 = nl.iter().find(|l| l.window_id == w1).unwrap();
    let l2 = nl.iter().find(|l| l.window_id == w2).unwrap();
    let l3 = nl.iter().find(|l| l.window_id == w3).unwrap();
    assert!(l1.row > l2.row, "w1 is now below w2");
    assert_eq!(l1.row, l3.row, "w1 and w3 share bottom row");
    assert!(l1.col > l3.col, "w1 is right of w3");
    assert!(l2.cols > l1.cols, "w2 is wider than w1 (w2 is full top)");
}
