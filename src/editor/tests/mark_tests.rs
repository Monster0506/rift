use super::common::{create_editor, drain_jobs, open_and_load, render_ascii, set_content};
use crate::document::manager::{Placement, RemovalIntent};
use crate::document::Document;
use crate::editor::Editor;
use crate::test_utils::MockTerminal;

fn press(editor: &mut Editor<MockTerminal>, sequence: &str) {
    for key in crate::key::notation::parse_key_sequence(sequence).unwrap() {
        editor.handle_key_press(key);
    }
}

fn cursor(editor: &mut Editor<MockTerminal>) -> (usize, usize) {
    let buf = editor.active_document().buffer();
    (buf.get_line(), buf.get_col())
}

#[test]
fn mark_keys_distinguish_indentation_from_the_exact_unicode_column_and_toggle_back() {
    let mut editor = create_editor();
    set_content(&mut editor, "first\n\t  λabc\nend");
    press(&mut editor, "j$'Aggl\"A");
    assert_eq!(cursor(&mut editor), (1, 3));
    press(&mut editor, "''");
    assert_eq!(cursor(&mut editor), (0, 1));
    press(&mut editor, "''");
    assert_eq!(cursor(&mut editor), (1, 3));
    press(&mut editor, "G`A");
    assert_eq!(cursor(&mut editor), (1, 6));
    assert!(!editor.active_document().is_dirty());
}

#[test]
fn mark_line_jump_handles_both_blank_and_whitespace_only_lines() {
    let mut editor = create_editor();
    set_content(&mut editor, "first\n\n   \nlast");
    press(&mut editor, "j'Aj$'Zgg\"Z");
    assert_eq!(cursor(&mut editor), (2, 0));
    press(&mut editor, "`Z");
    assert_eq!(cursor(&mut editor), (2, 2));
    press(&mut editor, "\"A");
    assert_eq!(cursor(&mut editor), (1, 0));
}

#[test]
fn marks_follow_insertions_at_the_anchor_and_undo_and_redo() {
    let mut editor = create_editor();
    set_content(&mut editor, "abc");
    press(&mut editor, "l'Biλ<Enter>x<Esc>gg`B");
    assert_eq!(cursor(&mut editor), (1, 1));
    press(&mut editor, "u`B");
    assert_eq!(cursor(&mut editor), (0, 1));
    press(&mut editor, "<C-r>`B");
    assert_eq!(cursor(&mut editor), (1, 1));
    press(&mut editor, "ggdd`B");
    assert_eq!(cursor(&mut editor), (0, 1));
}

#[test]
fn global_marks_cross_unsaved_buffers_and_reassignment_detaches_the_old_location() {
    let mut editor = create_editor();
    set_content(&mut editor, "first");
    let first = editor.active_document_id();
    press(&mut editor, "$'A");
    let doc = Document::new(editor.document_manager.next_id()).unwrap();
    let second = editor.open_buffer(doc, Placement::Background);
    editor.focus_document(second).unwrap();
    press(&mut editor, "isecond<Esc>`A");
    assert_eq!(editor.active_document_id(), first);
    assert_eq!(cursor(&mut editor), (0, 4));
    press(&mut editor, "''");
    assert_eq!(editor.active_document_id(), second);
    assert_eq!(cursor(&mut editor), (0, 5));
    press(&mut editor, "'A");
    editor.close_buffer(first, RemovalIntent::Normal).unwrap();
    press(&mut editor, "0`A");
    assert_eq!(cursor(&mut editor), (0, 5));
    assert!(editor.active_document().is_dirty());
}

#[test]
fn mark_listing_is_read_only_and_independent_of_the_lowercase_register() {
    let mut editor = create_editor();
    set_content(&mut editor, "first\nsecond");
    press(&mut editor, "\"ayiwjll'A:reg aA<Enter>");
    let text = editor.active_document().buffer().to_string();
    assert!(text.starts_with("first\n"), "{text}");
    assert!(text.ends_with(":2:3"), "{text}");
    let screen = render_ascii(&mut editor);
    assert!(screen.contains("\"A p r"), "{screen}");
    press(&mut editor, "GA!<Esc>:w<Enter>");
    assert!(editor.active_document().is_dirty());
    assert!(editor
        .state
        .notifications
        .iter_active()
        .any(|n| n.message.contains("Register A is read-only")));
    press(&mut editor, ":e!<Enter><Esc>gg`A");
    assert_eq!(cursor(&mut editor), (1, 2));
    press(&mut editor, "\"ap");
    assert_eq!(
        editor.active_document().buffer().to_string(),
        "first\nsecfirstond"
    );
}

#[test]
fn file_marks_reopen_closed_files_and_defer_both_jump_kinds_until_loaded() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("marked file.txt");
    std::fs::write(&file, "start\n  λabc\nend\n").unwrap();
    let mut editor = create_editor();
    let original = editor.active_document_id();
    open_and_load(&mut editor, &file);
    press(&mut editor, "j$'Z");
    for (key, col) in [("\"Z", 2), ("`Z", 5)] {
        let id = editor.active_document_id();
        editor.close_buffer(id, RemovalIntent::Normal).unwrap();
        assert_eq!(editor.active_document_id(), original);
        press(&mut editor, key);
        drain_jobs(&mut editor);
        assert_eq!(editor.active_document().display_name(), "marked file.txt");
        assert_eq!(cursor(&mut editor), (1, col));
    }
}

#[test]
fn saved_marks_survive_restart_and_track_edits_when_the_file_is_opened_normally() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("marked.txt");
    let marks = dir.path().join("marks");
    std::fs::write(&file, "first\nabc\n").unwrap();
    let mut first = create_editor();
    first.load_marks(marks.clone());
    open_and_load(&mut first, &file);
    press(&mut first, "jl'AInew<Enter><Esc>:w<Enter>");
    drain_jobs(&mut first);
    assert!(!first.active_document().is_dirty());
    let mut second = create_editor();
    second.load_marks(marks.clone());
    press(&mut second, "`A");
    drain_jobs(&mut second);
    assert_eq!(cursor(&mut second), (2, 1));
    let mut third = create_editor();
    third.load_marks(marks);
    open_and_load(&mut third, &file);
    press(&mut third, "ggIstart<Enter><Esc>`A");
    assert_eq!(cursor(&mut third), (3, 1));
}

#[test]
fn missing_mark_file_does_not_create_a_buffer_and_shorter_replacement_clamps_the_jump() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("gone.txt");
    std::fs::write(&file, "first\nsecond\nthird").unwrap();
    let mut editor = create_editor();
    let original = editor.active_document_id();
    open_and_load(&mut editor, &file);
    press(&mut editor, "G$'T");
    editor
        .close_buffer(editor.active_document_id(), RemovalIntent::Normal)
        .unwrap();
    std::fs::remove_file(&file).unwrap();
    press(&mut editor, "`T");
    assert_eq!(editor.active_document_id(), original);
    assert_eq!(editor.document_manager.tab_count(), 1);
    assert!(!file.exists());
    std::fs::write(&file, "xy\n").unwrap();
    press(&mut editor, "`T");
    drain_jobs(&mut editor);
    assert_eq!(cursor(&mut editor), (0, 1));
}
