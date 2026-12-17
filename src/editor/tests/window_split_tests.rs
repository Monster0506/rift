use super::common::*;
use super::*;

#[test]
fn splits_of_one_buffer_restore_their_own_cursor_positions() {
    let mut editor = editor_with_text("abcdefgh");
    let left = editor.split_tree.focused_window_id();
    let cause = crate::document::ops::CursorCause::User;
    editor.active_document().set_cursor(3, cause).unwrap();
    let doc = editor.active_document_id();
    let right = editor
        .split_window(crate::split::tree::SplitDirection::Vertical, doc)
        .unwrap();
    assert_eq!(editor.active_document().buffer().cursor(), 3);

    editor.active_document().set_cursor(6, cause).unwrap();
    editor.focus_window(left);
    assert_eq!(editor.active_document().buffer().cursor(), 3);
    editor.focus_window(right);
    assert_eq!(editor.active_document().buffer().cursor(), 6);
}

#[test]
fn exchanging_split_panes_restores_each_cursors_position_for_a_shared_buffer() {
    use crate::document::ops::CursorCause;
    use crate::split::tree::SplitDirection;

    let mut editor = editor_with_text("abcdefgh");
    let left = editor.split_tree.focused_window_id();
    let doc = editor.active_document_id();
    editor
        .active_document()
        .set_cursor(2, CursorCause::User)
        .unwrap();
    let right = editor.split_window(SplitDirection::Vertical, doc).unwrap();
    editor
        .active_document()
        .set_cursor(5, CursorCause::User)
        .unwrap();

    assert!(editor.swap_windows());
    assert_eq!(editor.split_tree.focused_window_id(), left);
    assert_eq!(editor.active_document().buffer().cursor(), 2);
    editor.focus_previous_window();
    assert_eq!(editor.split_tree.focused_window_id(), right);
    assert_eq!(editor.active_document().buffer().cursor(), 5);
}

#[test]
fn page_motions_use_the_height_of_the_focused_split() {
    let mut editor = editor_with_text(&"line\n".repeat(80));
    editor.execute_command_line("split");
    editor.update_and_render().unwrap();
    let page = editor.focused_viewport().visible_rows();
    assert!(page < editor.render_system.viewport.visible_rows());

    press(&mut editor, &keys("<PageDown>"));
    assert_eq!(editor.active_document().buffer().get_line(), page);
    press(&mut editor, &keys("<PageDown><PageUp>"));
    assert_eq!(editor.active_document().buffer().get_line(), page);
}

#[test]
fn showing_a_buffer_again_preserves_its_cursor_update_while_unfocused() {
    use crate::document::{manager::Placement, Document};

    let mut editor = editor_with_text("abcdefgh");
    let left = editor.split_tree.focused_window_id();
    let original = editor.active_document_id();
    let id = editor.document_manager.next_id();
    editor.open_buffer(Document::new(id).unwrap(), Placement::Background);
    editor
        .split_window(crate::split::tree::SplitDirection::Vertical, id)
        .unwrap();
    editor
        .document_manager
        .get_document_mut(original)
        .unwrap()
        .set_cursor(4, crate::document::ops::CursorCause::User)
        .unwrap();

    editor.focus_window(left);

    assert_eq!(editor.active_document().buffer().cursor(), 4);
}

#[test]
fn editing_targets_the_buffer_shown_by_the_focused_split() {
    use crate::document::{manager::Placement, ops::ContentKind, Document};

    let mut editor = editor_with_text("original");
    editor.execute_command_line("vsplit");
    let original = editor.active_document_id();
    let id = editor.document_manager.next_id();
    let mut preview = Document::new(id).unwrap();
    preview.replace_content("preview", ContentKind::Load);
    editor.open_buffer(preview, Placement::Background);
    editor.show_in_window(editor.split_tree.focused_window_id(), id);

    press(&mut editor, &keys("iX<Esc>"));

    assert_eq!(editor.active_document().buffer().to_string(), "Xpreview");
    let previous = editor.document_manager.get_document(original).unwrap();
    assert_eq!(previous.buffer().to_string(), "original");
}

#[test]
fn test_vsplit_divider_appears() {
    let mut editor = create_editor_sized(10, 40);
    set_content(&mut editor, "hello world\n");
    do_vsplit(&mut editor);
    let screen = render_ascii(&mut editor);
    assert!(
        screen.contains('│'),
        "vsplit divider should be visible\n{screen}"
    );
}

#[test]
fn test_resize_pane_moves_divider() {
    let mut editor = create_editor_sized(10, 40);
    set_content(&mut editor, "hello world\n");
    do_vsplit(&mut editor);

    let before = render_ascii(&mut editor);
    let before_col = before.lines().next().and_then(|l| l.find('│'));

    do_resize_pane(&mut editor, -5);

    let after = render_ascii(&mut editor);
    let after_col = after.lines().next().and_then(|l| l.find('│'));

    assert!(
        before_col.is_some() && after_col.is_some(),
        "divider should be present before and after\nbefore:\n{before}\nafter:\n{after}"
    );
    assert_ne!(
        before_col, after_col,
        "divider column should shift\nbefore:\n{before}\nafter:\n{after}"
    );
}

#[test]
fn test_resize_pane_only_shifts_divider_not_all_content() {
    let mut editor = create_editor_sized(10, 60);
    set_content(&mut editor, "hello world\n");
    do_vsplit(&mut editor);
    do_vsplit(&mut editor);

    let before = render_ascii(&mut editor);
    let before_divs = divider_cols(&before);

    do_resize_pane(&mut editor, -5);

    let after = render_ascii(&mut editor);
    let after_divs = divider_cols(&after);

    assert_eq!(
        before_divs.len(),
        after_divs.len(),
        "divider count unchanged\nbefore:\n{before}\nafter:\n{after}"
    );
    assert_eq!(
        before_divs[0], after_divs[0],
        "left divider fixed\nbefore:{before_divs:?} after:{after_divs:?}"
    );
    assert_ne!(
        before_divs[1], after_divs[1],
        "right divider moved\nbefore:{before_divs:?} after:{after_divs:?}"
    );
}

#[test]
fn test_pane_content_stays_within_boundary_after_resize() {
    let mut editor = create_editor_sized(10, 40);
    set_content(&mut editor, "AAAABBBBCCCCDDDDEEEEFFFFGGGGHHHH12345678\n");
    do_vsplit(&mut editor);
    do_resize_pane(&mut editor, -5);

    let screen = render_ascii(&mut editor);
    let cols = editor.render_system.compositor.cols();

    for line in screen.lines() {
        assert_eq!(
            line.chars().count(),
            cols,
            "row must be exactly {cols} chars wide"
        );
    }
    let div_col = screen.lines().next().and_then(|l| l.find('│'));
    assert!(
        div_col.is_some_and(|c| c > 0 && c < cols - 1),
        "divider should be inside the screen\n{screen}"
    );
}

#[test]
fn test_terminal_resize_updates_layout() {
    let mut editor = create_editor_sized(24, 80);
    set_content(&mut editor, "hello world\n");
    do_vsplit(&mut editor);

    editor.term.size = (24, 60);
    editor.render_system.resize(24, 60);
    editor.update_and_render().unwrap();

    assert_eq!(
        editor.render_system.compositor.cols(),
        60,
        "compositor should reflect new terminal width"
    );
}

#[test]
fn resize_that_moves_the_cursor_leaves_a_single_soft_cursor() {
    let mut editor = create_editor_sized(24, 40);
    set_content(&mut editor, &format!("{}\nbbbb\n", "a".repeat(60)));
    let second_line = editor
        .active_document()
        .buffer()
        .line_index
        .get_line_start(1);
    editor
        .active_document()
        .set_cursor(second_line, crate::document::ops::CursorCause::User)
        .unwrap();
    editor.update_and_render().unwrap();

    editor.term.size = (24, 80);
    editor.render_system.resize(24, 80);
    editor.update_and_render().unwrap();

    let layer = editor
        .render_system
        .compositor
        .get_layer(crate::layer::LayerPriority::CURSOR)
        .expect("cursor layer exists after a render");
    let cursors: Vec<(usize, usize)> = (0..layer.rows())
        .flat_map(|r| (0..layer.cols()).map(move |c| (r, c)))
        .filter(|&(r, c)| layer.get_cell(r, c).is_some())
        .collect();
    assert_eq!(cursors.len(), 1, "stale cursor cells: {cursors:?}");
}

#[test]
fn test_split_creates_second_window() {
    use crate::split::tree::SplitDirection;
    let mut editor = create_editor();
    assert_eq!(editor.split_tree.window_count(), 1);

    split_current(&mut editor, SplitDirection::Horizontal);
    assert_eq!(editor.split_tree.window_count(), 2);
}

#[test]
fn test_split_file_not_found_emits_error() {
    use crate::split::tree::SplitDirection;
    let mut editor = create_editor();

    editor.do_split_window(
        SplitDirection::Horizontal,
        crate::command_line::commands::types::SplitSubcommand::File(
            "nonexistent_file_xyz.txt".to_string(),
        ),
    );

    assert_eq!(editor.split_tree.window_count(), 1);
    assert!(!editor.state.notifications.is_empty());
}

fn animated_editor(text: &str) -> Editor<crate::test_utils::MockTerminal> {
    let mut editor = create_editor();
    editor.state.settings.motion = crate::motion::MotionSettings::default();
    load_text(&mut editor, text);
    editor.update_and_render().unwrap();
    editor
}

fn unpainted_cells(editor: &mut Editor<crate::test_utils::MockTerminal>) -> Vec<(usize, usize)> {
    editor.update_and_render().unwrap();
    let rows = editor.render_system.compositor.rows();
    let cols = editor.render_system.compositor.cols();
    let cells = editor.render_system.compositor.get_composited_slice();
    (0..rows - 1)
        .flat_map(|row| (0..cols).map(move |col| (row, col)))
        .filter(|&(row, col)| cells[row * cols + col].bg.is_none())
        .collect()
}

fn settle_split_motion(editor: &mut Editor<crate::test_utils::MockTerminal>) {
    editor.update_and_render().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    editor.update_and_render().unwrap();
    assert!(editor.split_frame.is_none(), "the split animation ends");
}

fn close_and_check_every_frame(
    editor: &mut Editor<crate::test_utils::MockTerminal>,
    closed: crate::split::window::WindowId,
) {
    settle_split_motion(editor);
    assert!(
        unpainted_cells(editor).is_empty(),
        "a settled layout is fully painted"
    );
    let shown = editor.split_tree.window_count();
    assert!(editor.close_window(closed));
    for _ in 0..4 {
        let gaps = unpainted_cells(editor);
        assert!(editor.split_frame.is_some(), "the close animates");
        assert_eq!(
            compositor_ascii(editor).matches("one").count(),
            shown,
            "every window, the closing one included, still shows its text"
        );
        assert!(
            gaps.is_empty(),
            "{} cells show the terminal background mid-close, first {:?}",
            gaps.len(),
            gaps.first()
        );
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
    settle_split_motion(editor);
    assert!(
        editor.split_tree.drawable_window(closed).is_none(),
        "the closed window is dropped once it has slid out"
    );
}

#[test]
fn closing_the_last_right_split_paints_every_cell_while_it_slides_out() {
    use crate::split::tree::SplitDirection;
    let mut editor = animated_editor("one\ntwo\n");
    let doc = editor.active_document_id();
    let right = editor.split_window(SplitDirection::Vertical, doc).unwrap();
    close_and_check_every_frame(&mut editor, right);
}

#[test]
fn closing_a_lower_split_paints_every_cell_while_it_slides_out() {
    use crate::split::tree::SplitDirection;
    let mut editor = animated_editor("one\ntwo\n");
    let doc = editor.active_document_id();
    let lower = editor
        .split_window(SplitDirection::Horizontal, doc)
        .unwrap();
    close_and_check_every_frame(&mut editor, lower);
}

#[test]
fn closing_an_unfocused_split_paints_every_cell_while_it_slides_out() {
    use crate::split::tree::SplitDirection;
    let mut editor = animated_editor("one\ntwo\n");
    let left = editor.split_tree.focused_window_id();
    let doc = editor.active_document_id();
    editor.split_window(SplitDirection::Vertical, doc).unwrap();
    close_and_check_every_frame(&mut editor, left);
}

#[test]
fn closing_a_nested_split_paints_every_cell_while_it_slides_out() {
    use crate::split::tree::SplitDirection;
    let mut editor = animated_editor("one\ntwo\n");
    let doc = editor.active_document_id();
    editor.split_window(SplitDirection::Vertical, doc).unwrap();
    let lower_right = editor
        .split_window(SplitDirection::Horizontal, doc)
        .unwrap();
    close_and_check_every_frame(&mut editor, lower_right);
}

#[test]
fn a_split_whose_buffer_closes_mid_slide_is_filled_with_the_editor_background() {
    use crate::split::tree::SplitDirection;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("other.txt");
    std::fs::write(&path, "other\n").unwrap();
    let mut editor = animated_editor("one\ntwo\n");
    let doc = editor.active_document_id();
    let right = editor.split_window(SplitDirection::Vertical, doc).unwrap();
    open_and_load(&mut editor, &path);
    let other = editor.active_document_id();
    settle_split_motion(&mut editor);

    assert!(editor.close_window(right));
    editor
        .close_buffer(other, crate::document::manager::RemovalIntent::Force)
        .unwrap();
    assert!(editor.document_manager.get_document(other).is_none());
    let gaps = unpainted_cells(&mut editor);
    assert!(editor.split_frame.is_some(), "the close animates");
    assert!(gaps.is_empty(), "{} unpainted cells", gaps.len());
}
