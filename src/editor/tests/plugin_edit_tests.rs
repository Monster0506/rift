use super::common::*;
use crate::document::ops::CursorCause;
use crate::document::DocumentId;
use crate::plugin::PluginMutation;

fn apply(
    text: &str,
    cursor: usize,
    mutation: impl FnOnce(DocumentId) -> PluginMutation,
) -> (String, usize) {
    let mut editor = create_editor();
    load_text(&mut editor, text);
    editor
        .active_document()
        .set_cursor(cursor, CursorCause::Programmatic)
        .unwrap();
    let buf = editor.active_document().id;
    editor.plugin_host.queue_mutation(mutation(buf));
    editor.apply_plugin_mutations();
    let doc = editor.active_document();
    (doc.buffer().to_string(), doc.buffer().cursor())
}

fn replace_lines(
    start: usize,
    end: usize,
    lines: &[&str],
) -> impl FnOnce(DocumentId) -> PluginMutation {
    let lines = lines.iter().map(ToString::to_string).collect();
    move |buf| PluginMutation::ReplaceLines {
        buf,
        start,
        end,
        lines,
    }
}

fn text_edit(start: usize, end: usize, text: &str) -> crate::document::ops::TextEdit {
    crate::document::ops::TextEdit {
        start,
        end,
        text: text.to_string(),
    }
}

#[test]
fn replace_lines_on_a_middle_line_keeps_the_following_line_break_and_shifts_a_later_cursor() {
    let (text, cursor) = apply("one\ntwo\nthree", 10, replace_lines(2, 2, &["TWO!!"]));
    assert_eq!(text, "one\nTWO!!\nthree");
    assert_eq!(&text[cursor..], "ree");
}

#[test]
fn replace_lines_on_the_last_line_adds_no_line_break_and_leaves_an_earlier_cursor() {
    let (text, cursor) = apply(
        "one\ntwo\nthree",
        1,
        replace_lines(3, 3, &["THREE", "four"]),
    );
    assert_eq!(text, "one\ntwo\nTHREE\nfour");
    assert_eq!(cursor, 1);
}

#[test]
fn replace_lines_with_an_empty_list_deletes_whole_lines() {
    let (text, cursor) = apply("one\ntwo\nthree", 9, replace_lines(2, 2, &[]));
    assert_eq!(text, "one\nthree");
    assert_eq!(&text[cursor..], "hree");

    let (text, cursor) = apply("one\ntwo\nthree", 10, replace_lines(3, 3, &[]));
    assert_eq!(text, "one\ntwo");
    assert_eq!(cursor, text.len());
}

#[test]
fn rewriting_the_cursor_line_keeps_the_cursor_column() {
    let (text, cursor) = apply("one\ntwo\nthree", 6, replace_lines(2, 2, &["TWO"]));
    assert_eq!(text, "one\nTWO\nthree");
    assert_eq!(cursor, 6);

    let (text, cursor) = apply("one\nlonger\nthree", 9, replace_lines(2, 2, &["ab"]));
    assert_eq!(text, "one\nab\nthree");
    assert_eq!(cursor, 6, "a column past the new line's end clamps to it");
}

#[test]
fn text_edits_shift_a_later_cursor_and_leave_one_at_or_before_the_edit() {
    let insert = |at: usize| {
        move |buf| PluginMutation::ReplaceText {
            buf,
            edits: vec![text_edit(at, at, "XX")],
        }
    };
    let (text, cursor) = apply("abc\ndef", 5, insert(0));
    assert_eq!(text, "XXabc\ndef");
    assert_eq!(&text[cursor..], "ef");

    let (_, cursor) = apply("abc\ndef", 5, insert(5));
    assert_eq!(cursor, 5, "text inserted at the cursor goes after it");

    let (_, cursor) = apply("abc\ndef", 5, insert(6));
    assert_eq!(cursor, 5);
}

#[test]
fn several_text_edits_in_one_write_each_shift_the_cursor() {
    let (text, cursor) = apply("abc\ndef", 5, |buf| PluginMutation::ReplaceText {
        buf,
        edits: vec![text_edit(0, 1, ""), text_edit(0, 0, "1234")],
    });
    assert_eq!(text, "1234bc\ndef");
    assert_eq!(&text[cursor..], "ef");
}

#[test]
fn lua_reads_back_the_same_cursor_the_editor_keeps_after_a_write() {
    let mut editor = create_editor();
    load_text(&mut editor, "one\ntwo\nthree");
    editor.plugin_host.mark_lua_used();
    editor.update_and_render().unwrap();
    editor.update_lua_state();
    let error = editor.plugin_host.lua_exec(
        "local w = rift.win()
         w:set_cursor({ row = 3, col = 2 })
         rift.buf():set_text({ start = { row = 1, col = 0 }, stop = { row = 1, col = 0 } }, 'zero\\n')
         local c = w:cursor()
         assert(c.row == 4 and c.col == 2, rift.inspect(c))",
    );
    assert!(error.is_none(), "{error:?}");
    editor.apply_plugin_mutations();
    let doc = editor.active_document();
    let text = doc.buffer().to_string();
    assert_eq!(text, "zero\none\ntwo\nthree");
    assert_eq!(&text[doc.buffer().cursor()..], "ree");
}

#[test]
fn plugin_line_writes_leave_read_only_buffers_unchanged() {
    for mutation in [
        Box::new(|buf| PluginMutation::ReplaceText {
            buf,
            edits: vec![crate::document::ops::TextEdit {
                start: 13,
                end: 13,
                text: "\nfour".to_string(),
            }],
        }) as Box<dyn FnOnce(DocumentId) -> PluginMutation>,
        Box::new(replace_lines(2, 2, &["TWO"])),
    ] {
        let mut editor = create_editor();
        load_text(&mut editor, "one\ntwo\nthree");
        editor.active_document().set_read_only(true);
        let buf = editor.active_document().id;
        editor.plugin_host.queue_mutation(mutation(buf));
        editor.apply_plugin_mutations();
        assert_eq!(
            editor.active_document().buffer().to_string(),
            "one\ntwo\nthree"
        );
    }
}

#[test]
fn writes_queued_for_a_closed_buffer_do_not_reach_the_active_one() {
    let (text, _) = apply("one", 0, |_| PluginMutation::ReplaceText {
        buf: DocumentId::new(9999),
        edits: vec![text_edit(0, 0, "stray ")],
    });
    assert_eq!(text, "one");
}
