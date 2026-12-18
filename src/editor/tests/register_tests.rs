use super::*;
use crate::replay::backend::ReplayBackend;

fn editor(text: &str) -> Editor<ReplayBackend<std::io::Sink>> {
    let backend = ReplayBackend::new(std::io::sink(), 24, 80);
    let mut editor = Editor::new(backend).unwrap();
    let doc = editor.active_document();
    doc.replace_content(text, crate::document::ops::ContentKind::Render);
    doc.move_cursor(crate::action::Motion::StartOfFile);
    editor
}

fn press(editor: &mut Editor<ReplayBackend<std::io::Sink>>, keys: &str) {
    let keys = crate::key::notation::parse_key_sequence(keys).unwrap();
    editor.term.push_keys(keys);
    while editor.term.poll(std::time::Duration::ZERO).unwrap() {
        editor.tick().unwrap();
    }
}

fn text_after(text: &str, keys: &str) -> String {
    let mut editor = editor(text);
    press(&mut editor, keys);
    editor.active_document().buffer().to_string()
}

fn notifications(editor: &Editor<ReplayBackend<std::io::Sink>>) -> Vec<String> {
    editor
        .state
        .notifications
        .iter_active()
        .map(|n| n.message.clone())
        .collect()
}

#[test]
fn counts_before_and_after_a_register_multiply() {
    assert_eq!(text_after("abcdefghij", "2\"a3x"), "ghij");
    assert_eq!(text_after("abcdefghij", "\"a3x"), "defghij");
    assert_eq!(text_after("abcdefghij", "3\"ax"), "defghij");
}

#[test]
fn an_unknown_register_is_reported_and_the_next_command_runs_normally() {
    let mut editor = editor("abc");
    press(&mut editor, "\"Ax");
    assert_eq!(editor.active_document().buffer().to_string(), "bc");
    assert!(
        notifications(&editor)
            .iter()
            .any(|m| m == "No register named A"),
        "{:?}",
        notifications(&editor)
    );
}

#[test]
fn escape_cancels_a_pending_register_name() {
    assert_eq!(text_after("abc", "\"<Esc>x"), "bc");
    assert_eq!(text_after("abcdef", "3\"<Esc>x"), "bcdef");
}

#[test]
fn a_register_chosen_in_visual_mode_is_not_replayed_by_dot() {
    assert_eq!(text_after("abcdef", "v\"ad.x"), "def");
}
