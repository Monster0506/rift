use super::*;
use crate::replay::backend::ReplayBackend;

fn new_editor(text: &str) -> Editor<ReplayBackend<std::io::Sink>> {
    #[cfg(feature = "system_clipboard")]
    crate::clipboard::set_test_clipboard(Ok(None));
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
    let mut editor = new_editor(text);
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

fn clip_text(clip: &crate::clipboard::Clip) -> (String, crate::wrap::RangeKind) {
    (
        clip.text().iter().map(ToString::to_string).collect(),
        clip.kind(),
    )
}

fn named(
    editor: &Editor<ReplayBackend<std::io::Sink>>,
    name: char,
) -> Option<(String, crate::wrap::RangeKind)> {
    let slot = u8::try_from(name).unwrap() - b'a';
    editor.registers.named.get(slot).map(clip_text)
}

fn ring_top(editor: &Editor<ReplayBackend<std::io::Sink>>) -> Option<String> {
    editor
        .clipboard_ring
        .most_recent()
        .map(|clip| clip_text(clip).0)
}

#[test]
fn named_registers_survive_restart_without_persisting_the_ring() {
    let dir = tempfile::tempdir().unwrap();
    let open = |text| {
        let mut editor = new_editor(text);
        editor.load_named_registers(dir.path().join("registers"));
        editor
    };
    let mut first = open("one\ntwo\n");
    let mut second = open("three\n");
    press(&mut first, "\"ayyj\"ayy");
    press(&mut second, "\"zyiw");
    let mut restored = open("x\n");
    assert!(ring_top(&restored).is_none());
    press(&mut restored, "\"ap\"zP");
    assert_eq!(
        restored.active_document().buffer().to_string(),
        "x\nthreetwo\n"
    );
}

#[test]
fn a_failed_save_keeps_the_named_yank_in_memory() {
    let dir = tempfile::tempdir().unwrap();
    let mut editor = new_editor("abc");
    let path = dir.path().join("registers");
    editor.load_named_registers(path.clone());
    std::fs::write(path, "not a directory").unwrap();
    press(&mut editor, "\"ayiw\"aP");
    assert_eq!(editor.active_document().buffer().to_string(), "abcabc");
    assert!(notifications(&editor)
        .iter()
        .any(|msg| msg.contains("Could not save register a")));
}

#[test]
fn a_named_yank_fills_the_register_and_the_ring() {
    use crate::wrap::RangeKind::{Charwise, Linewise};

    for (text, keys, want) in [
        ("one\ntwo\n", "\"ayy", ("one\n", Linewise)),
        ("one\ntwo\n", "\"a2yy", ("one\ntwo\n", Linewise)),
        ("one two", "\"adw", ("one ", Charwise)),
        ("one two", "\"ax", ("o", Charwise)),
        ("one two", "\"aD", ("one two", Charwise)),
        ("one two", "\"acwX<Esc>", ("one", Charwise)),
        ("one two", "vl\"ay", ("on", Charwise)),
        ("one two", "vl\"acX<Esc>", ("on", Charwise)),
    ] {
        let mut editor = new_editor(text);
        press(&mut editor, keys);
        assert_eq!(
            named(&editor, 'a'),
            Some((want.0.to_string(), want.1)),
            "{keys}"
        );
        assert_eq!(ring_top(&editor).as_deref(), Some(want.0), "{keys}");
    }
}

#[cfg(feature = "system_clipboard")]
#[test]
fn system_register_copies_operators_to_the_clipboard_and_ring_only_when_explicit() {
    for (keys, expected) in [
        ("\"+yy", "one two\n"),
        ("\"+yiw", "one"),
        ("d\"+w", "one "),
        ("\"+x", "o"),
        ("\"+cwX<Esc>", "one"),
        ("vl\"+y", "on"),
        ("vl\"+d", "on"),
        ("vl\"+cX<Esc>", "on"),
    ] {
        let mut editor = new_editor("one two\nnext\n");
        press(&mut editor, keys);
        assert_eq!(ring_top(&editor).as_deref(), Some(expected), "{keys}");
        press(&mut editor, "Gyydd");
        assert_eq!(
            crate::clipboard::read_system_clipboard_text()
                .unwrap()
                .as_deref(),
            Some(expected),
            "{keys}"
        );
    }
}

#[cfg(feature = "system_clipboard")]
#[test]
fn system_register_and_shortcuts_paste_fresh_text_and_infer_linewise() {
    for (keys, expected) in [
        ("\"+p", "x\none\ntwo\n"),
        ("gp", "x\none\ntwo\n"),
        ("\"+P", "one\ntwo\nx\n"),
        ("gP", "one\ntwo\nx\n"),
    ] {
        let mut editor = new_editor("x\n");
        press(&mut editor, "yy");
        crate::clipboard::set_test_clipboard(Ok(Some("one\r\ntwo\r\n".into())));
        press(&mut editor, keys);
        assert_eq!(
            editor.active_document().buffer().to_string(),
            expected,
            "{keys}"
        );
        assert_eq!(ring_top(&editor).as_deref(), Some("x\n"));
        crate::clipboard::set_test_clipboard(Ok(Some("λ".into())));
        press(&mut editor, "gg0v\"+p");
        assert!(editor
            .active_document()
            .buffer()
            .to_string()
            .starts_with('λ'));
        assert_eq!(ring_top(&editor).as_deref(), Some("x\n"));
    }
}

#[cfg(feature = "system_clipboard")]
#[test]
fn system_register_inserts_multiline_text_and_flattens_prompts() {
    let mut editor = new_editor("x");
    crate::clipboard::set_test_clipboard(Ok(Some("a\r\nb".into())));
    press(&mut editor, "A<C-r>+<Esc>");
    assert_eq!(editor.active_document().buffer().to_string(), "xa\nb");
    for prompt in [":", "/"] {
        press(&mut editor, &format!("{prompt}<C-r>+"));
        assert_eq!(editor.state.command_line, "ab");
        press(&mut editor, "<Esc>");
    }
}

#[cfg(feature = "system_clipboard")]
#[test]
fn system_register_edit_checks_the_external_value_before_saving_any_row() {
    let mut editor = new_editor("first");
    crate::clipboard::set_test_clipboard(Ok(Some("old\r\n".into())));
    press(&mut editor, "\"ayiw:reg a+<Enter>");
    assert_eq!(editor.active_document().buffer().to_string(), "first\nold");
    press(&mut editor, "ggA!<Esc>jAedited<Esc>");
    crate::clipboard::set_test_clipboard(Ok(Some("external\n".into())));
    press(&mut editor, ":w<Enter>");
    assert!(editor.active_document().is_dirty());
    assert_eq!(named(&editor, 'a').unwrap().0, "first");
    assert_eq!(
        crate::clipboard::read_system_clipboard_text()
            .unwrap()
            .unwrap(),
        "external\n"
    );
    assert!(notifications(&editor)
        .iter()
        .any(|s| s.contains("Register + changed")));
    press(&mut editor, ":e!<Enter>GA!<Enter>more<Esc>:w<Enter>");
    assert!(!editor.active_document().is_dirty());
    assert_eq!(
        crate::clipboard::read_system_clipboard_text()
            .unwrap()
            .unwrap(),
        "external!\nmore\n"
    );
    assert_eq!(ring_top(&editor).as_deref(), Some("first"));
}

#[cfg(feature = "system_clipboard")]
#[test]
fn empty_system_register_is_editable_and_never_creates_a_register_file() {
    let mut editor = new_editor("x");
    let dir = tempfile::tempdir().unwrap();
    editor.load_named_registers(dir.path().to_owned());
    press(
        &mut editor,
        "\"+p:reg +<Enter>Ivalue<Esc>:w<Enter><Esc>\"+p",
    );
    assert_eq!(editor.active_document().buffer().to_string(), "xvalue");
    press(&mut editor, ":reg<Enter>");
    assert!(editor
        .active_document()
        .buffer()
        .to_string()
        .ends_with("\nvalue"));
    press(&mut editor, ":reg +<Enter>dd:w<Enter>");
    assert_eq!(crate::clipboard::read_system_clip().unwrap(), None);
    assert!(dir.path().read_dir().unwrap().next().is_none());
}

#[cfg(feature = "system_clipboard")]
#[test]
fn unavailable_system_clipboard_reports_failure_and_keeps_cuts_recoverable() {
    let mut editor = new_editor("one two");
    crate::clipboard::set_test_clipboard(Err("System clipboard is unavailable"));
    press(&mut editor, "\"+p");
    assert_eq!(editor.active_document().buffer().to_string(), "one two");
    assert!(notifications(&editor)
        .iter()
        .any(|s| s.contains("unavailable")));
    press(&mut editor, "\"+dw");
    assert_eq!(ring_top(&editor).as_deref(), Some("one "));
    assert!(notifications(&editor)
        .iter()
        .any(|s| s.contains("clipboard write failed")));
    press(&mut editor, "P");
    assert_eq!(editor.active_document().buffer().to_string(), "one two");
}

#[cfg(feature = "system_clipboard")]
#[test]
fn system_register_write_failure_preserves_unsaved_rows_for_retry() {
    let mut editor = new_editor("first");
    crate::clipboard::set_test_clipboard(Ok(Some("second".into())));
    press(&mut editor, "\"ayiw:reg a+<Enter>ggA1<Esc>jA2<Esc>");
    crate::clipboard::fail_next_clipboard_write();
    press(&mut editor, ":w<Enter>");
    assert!(editor.active_document().is_dirty());
    assert_eq!(
        editor.active_document().buffer().to_string(),
        "first1\nsecond2"
    );
    assert_eq!(named(&editor, 'a').unwrap().0, "first");
    assert_eq!(
        crate::clipboard::read_system_clipboard_text()
            .unwrap()
            .as_deref(),
        Some("second")
    );
    assert!(notifications(&editor)
        .iter()
        .any(|s| s.contains("clipboard write failed")));
    press(&mut editor, ":w<Enter>");
    assert!(!editor.active_document().is_dirty());
    assert_eq!(named(&editor, 'a').unwrap().0, "first1");
    assert_eq!(
        crate::clipboard::read_system_clipboard_text()
            .unwrap()
            .as_deref(),
        Some("second2")
    );
}

#[test]
fn unavailable_system_register_does_not_open_an_unwritable_view_or_replace_the_filter() {
    let mut editor = new_editor("abc");
    #[cfg(feature = "system_clipboard")]
    crate::clipboard::set_test_clipboard(Err("System clipboard is unavailable"));
    let original = editor.active_document_id();
    press(&mut editor, ":reg +<Enter>");
    assert_eq!(editor.active_document_id(), original);
    assert!(editor.document_manager.find_registers_doc_id().is_none());
    assert!(notifications(&editor)
        .iter()
        .any(|s| s.contains("unavailable")));
    press(&mut editor, "\"ayiw:reg a<Enter>:reg +<Enter>");
    assert_eq!(
        editor.active_document().registers_filter().as_deref(),
        Some("a")
    );
    assert_eq!(editor.active_document().buffer().to_string(), "abc");
}

#[cfg(feature = "system_clipboard")]
#[test]
fn failed_system_register_reload_does_not_discard_pending_edits() {
    let mut editor = new_editor("source");
    crate::clipboard::set_test_clipboard(Ok(Some("old".into())));
    press(&mut editor, ":reg +<Enter>A!<Esc>");
    crate::clipboard::set_test_clipboard(Err("System clipboard did not respond"));
    press(&mut editor, ":e!<Enter>");
    assert!(editor.active_document().is_dirty());
    assert_eq!(editor.active_document().buffer().to_string(), "old!");
    crate::clipboard::set_test_clipboard(Ok(Some("new".into())));
    press(&mut editor, ":e!<Enter>");
    assert!(!editor.active_document().is_dirty());
    assert_eq!(editor.active_document().buffer().to_string(), "new");
}

#[cfg(feature = "system_clipboard")]
#[test]
fn system_register_captures_the_newest_ring_entry_for_multiple_selections() {
    for command in ["y", "d", "cX<Esc>"] {
        let mut editor = new_editor("abc xyz");
        press(&mut editor, &format!("ve<Esc>wve\"+{command}"));
        assert_eq!(ring_top(&editor).as_deref(), Some("abc"), "{command}");
        assert_eq!(clip_text(editor.clipboard_ring.get(1).unwrap()).0, "xyz");
        assert_eq!(
            crate::clipboard::read_system_clipboard_text()
                .unwrap()
                .as_deref(),
            Some("abc")
        );
    }
}

#[cfg(feature = "system_clipboard")]
#[test]
fn system_register_replaces_banked_ranges_as_one_undo_step_without_swapping_the_ring() {
    for paste in ["\"+p", "\"+P", "gp", "gP"] {
        let mut editor = new_editor("source abc xyz");
        crate::clipboard::set_test_clipboard(Ok(Some("X".into())));
        press(&mut editor, &format!("yiwwve<Esc>wve{paste}"));
        assert_eq!(
            editor.active_document().buffer().to_string(),
            "source X X",
            "{paste}"
        );
        assert_eq!(ring_top(&editor).as_deref(), Some("source"));
        press(&mut editor, "u");
        assert_eq!(
            editor.active_document().buffer().to_string(),
            "source abc xyz"
        );
    }
}

#[cfg(feature = "system_clipboard")]
#[test]
fn system_register_paste_commits_a_ghost_without_restoring_it_or_starting_ring_cycling() {
    for paste in ["\"+p", "gp"] {
        let mut editor = new_editor("one\ntwo\nthree\n");
        editor.execute_command_line("set ghostcut");
        crate::clipboard::set_test_clipboard(Ok(Some("external\n".into())));
        press(&mut editor, "Gyyggdd");
        assert_eq!(editor.active_document().ghost_count(), 1);
        press(&mut editor, &format!("{paste}<C-n>"));
        assert_eq!(
            editor.active_document().buffer().to_string(),
            "two\nexternal\nthree\n",
            "{paste}"
        );
        assert_eq!(editor.active_document().ghost_count(), 0);
        assert_eq!(ring_top(&editor).as_deref(), Some("one\n"));
    }
}

#[cfg(not(feature = "system_clipboard"))]
#[test]
fn system_register_cannot_cut_without_clipboard_support() {
    let mut editor = new_editor("one two");
    press(&mut editor, "\"+dw\"+p");
    assert_eq!(editor.active_document().buffer().to_string(), "one two");
    assert_eq!(ring_top(&editor), None);
    assert!(notifications(&editor)
        .iter()
        .any(|s| s.contains("unavailable in this build")));
}

#[test]
fn putting_from_a_named_register_ignores_later_yanks() {
    assert_eq!(text_after("one\ntwo\n", "\"ayyjyy\"ap"), "one\ntwo\none\n");
    assert_eq!(text_after("one\ntwo\n", "\"ayyj\"aP"), "one\none\ntwo\n");
    assert_eq!(text_after("one two", "\"adwP\"aP"), "one one two");
}

#[test]
fn putting_from_a_named_register_replaces_a_visual_selection() {
    assert_eq!(text_after("one\ntwo\n", "\"ayyjV\"ap"), "one\none\n");
}

#[test]
fn explicit_ring_puts_do_not_restore_a_pending_ghost() {
    for (keys, expected) in [
        ("ddp", "a\nb\nc\n"),
        ("dd\"0p", "b\na\nc\n"),
        ("dd\"\"p", "b\na\nc\n"),
    ] {
        let mut editor = new_editor("a\nb\nc\n");
        editor
            .set_option(
                "ghostcut",
                Some("true"),
                crate::command_line::settings::resolver::OptionScope::Global,
            )
            .unwrap();
        press(&mut editor, keys);
        assert_eq!(
            editor.active_document().buffer().to_string(),
            expected,
            "{keys}"
        );
        assert_eq!(editor.active_document().ghost_count(), 0);
    }
}

#[test]
fn a_register_selected_after_an_operator_keeps_counts_and_cancels_on_bad_input() {
    let mut editor = new_editor("a\nb\nc\nd\ne\n");
    press(&mut editor, "2y\"a2y");
    assert_eq!(named(&editor, 'a').unwrap().0, "a\nb\nc\nd\n");
    for keys in ["d\"*w", "d\"Aw", "d\"<Esc>w"] {
        assert_eq!(text_after("one two", keys), "one two", "{keys}");
    }
}

#[test]
fn numbered_registers_read_the_ring_and_cycle_from_there() {
    let mut editor = new_editor("a\nb\nc\nd\n");
    press(&mut editor, "yyjyyjyyjyy");
    assert_eq!(ring_top(&editor).as_deref(), Some("d\n"));
    press(&mut editor, "\"2P");
    assert_eq!(
        editor.active_document().buffer().to_string(),
        "a\nb\nc\nb\nd\n"
    );
    press(&mut editor, "<C-n>");
    assert_eq!(
        editor.active_document().buffer().to_string(),
        "a\nb\nc\na\nd\n"
    );
}

#[test]
fn cycling_after_a_named_put_does_nothing() {
    let mut editor = new_editor("one\ntwo\n");
    press(&mut editor, "\"ayyjyy\"ap<C-n>");
    assert_eq!(
        editor.active_document().buffer().to_string(),
        "one\ntwo\none\n"
    );
}

#[test]
fn command_and_search_registers_put_their_last_text() {
    assert_eq!(text_after("one two", ":noh<Enter>\":P"), "nohone two");
    assert_eq!(text_after("one two", "/two<Enter>0\"/P"), "twoone two");
}

#[test]
fn the_dot_register_holds_the_text_typed_in_the_last_insert() {
    for (keys, want) in [
        ("ihello<Esc>0\".P", "hellohello"),
        ("ihelx<BS>lo<Esc>0\".P", "hellohello"),
        ("ione two<C-w>three<Esc>0\".P", "one threeone three"),
        ("ifirst<Esc>asecond<Esc>0\".P", "secondfirstsecond"),
        ("ikeep<Esc>i<Esc>0\".P", "keepkeep"),
    ] {
        assert_eq!(text_after("", keys), want, "{keys}");
    }
}

#[test]
fn normal_escape_closes_registers_and_restores_the_opening_view_not_the_adjacent_tab() {
    use crate::document::{manager::Placement, Document};
    let mut editor = new_editor(&"long line\n".repeat(90));
    let original = editor.active_document_id();
    let other = Document::new(editor.document_manager.next_id()).unwrap();
    editor.open_buffer(other, Placement::Background);
    press(&mut editor, "60Gll");
    editor.update_and_render().unwrap();
    let cursor = editor.active_document().buffer().cursor();
    let scroll = editor.focused_viewport().scroll_position();
    press(&mut editor, ":reg<Enter>:reg a<Enter>");
    let listing = editor.active_document_id();
    press(&mut editor, "<Esc>");
    assert_eq!(editor.active_document_id(), original);
    assert_eq!(editor.active_document().buffer().cursor(), cursor);
    assert_eq!(editor.focused_viewport().scroll_position(), scroll);
    assert!(editor.document_manager.get_document(listing).is_none());
    assert!(!editor.exit_requested());
}

#[test]
fn register_escape_exits_insert_and_visual_before_dismissing_and_keeps_unsaved_changes() {
    let mut editor = new_editor("source");
    let original = editor.active_document_id();
    press(&mut editor, ":reg a<Enter>Iedited<Esc>");
    assert!(editor.active_document().is_registers());
    assert_eq!(editor.current_mode, crate::mode::Mode::Normal);
    press(&mut editor, "<Esc>");
    assert!(editor.active_document().is_dirty());
    assert_eq!(editor.active_document().buffer().to_string(), "edited");
    assert!(named(&editor, 'a').is_none());
    press(&mut editor, ":w<Enter>v<Esc>");
    assert!(editor.active_document().is_registers());
    press(&mut editor, "<Esc>");
    assert_eq!(editor.active_document_id(), original);
    assert_eq!(named(&editor, 'a').unwrap().0, "edited");
}

#[test]
fn register_escape_restores_each_split_without_closing_a_window() {
    use crate::document::{manager::Placement, Document};
    let mut editor = new_editor("left");
    let left = editor.split_tree.focused_window_id();
    let first = editor.active_document_id();
    let other = Document::new(editor.document_manager.next_id()).unwrap();
    let second = editor.open_buffer(other, Placement::Background);
    let right = editor
        .split_window(crate::split::tree::SplitDirection::Vertical, second)
        .unwrap();
    press(&mut editor, ":reg<Enter>");
    editor.focus_window(left);
    press(&mut editor, ":reg<Enter><Esc>");
    assert_eq!(editor.split_tree.focused_window_id(), left);
    assert_eq!(editor.split_tree.window_count(), 2);
    assert_eq!(editor.active_document_id(), first);
    assert_eq!(
        editor.split_tree.get_window(right).unwrap().document_id,
        second
    );
    assert!(editor.document_manager.find_registers_doc_id().is_none());
}

#[test]
fn the_registers_command_lists_every_register_in_use() {
    let mut editor = new_editor("one\ttwo\nthree\n");
    press(&mut editor, "\"ayyj\"byiwiX<Esc>/thr<Enter>:reg<Enter>");
    assert!(editor.active_document().is_registers());
    assert_eq!(
        editor.active_document().buffer().to_string(),
        "three\none\ttwo\none\ttwo\nthree\nX\nreg\nthr"
    );
}

#[test]
fn the_registers_command_filters_by_name_and_follows_changes() {
    let mut editor = new_editor("one\ntwo\n");
    let text_doc = editor.active_document_id();
    press(&mut editor, "\"ayy:reg a:<Enter>");
    let listing = editor.active_document_id();
    assert_eq!(editor.active_document().buffer().to_string(), "one\nreg a:");
    editor.focus_document(text_doc).unwrap();
    press(&mut editor, "j\"ayy");
    let text = editor
        .document_manager
        .get_document(listing)
        .unwrap()
        .buffer()
        .to_string();
    assert_eq!(text, "two\nreg a:");
}

#[test]
fn unnamed_register_filter_edits_zero_and_lists_it_only_once() {
    let mut editor = new_editor("one\ntwo\n");
    press(&mut editor, "yyjyy:reg \"<Enter>");
    assert_eq!(editor.active_document().buffer().to_string(), "two");
    press(&mut editor, "A!<Esc>:w<Enter>");
    assert_eq!(ring_top(&editor).as_deref(), Some("two!\n"));
    press(&mut editor, ":registers \"0 1<Enter>");
    assert_eq!(editor.active_document().buffer().to_string(), "two!\none");
}

#[test]
fn inline_register_edits_follow_annotations_across_lines_and_restart() {
    use crate::wrap::RangeKind::{Charwise, Linewise};
    let dir = tempfile::tempdir().unwrap();
    let mut editor = new_editor("one\ttwo\nthree\n");
    editor.load_named_registers(dir.path().to_owned());
    press(&mut editor, "\"ayyj\"byiw:reg ab<Enter>");
    let listing = editor.active_document_id();
    press(
        &mut editor,
        "Iλ<Esc>A!<Enter>more<Esc>jIbefore-<Esc>A-after<Esc>",
    );
    assert_eq!(editor.active_document_id(), listing);
    assert_eq!(
        editor.active_document().buffer().to_string(),
        "λone\ttwo!\nmore\nbefore-three-after"
    );
    assert!(editor.active_document().is_dirty());
    assert_eq!(named(&editor, 'a').unwrap().0, "one\ttwo\n");
    press(&mut editor, ":w<Enter>");
    assert!(!editor.active_document().is_dirty());
    assert_eq!(ring_top(&editor).as_deref(), Some("three"));
    let mut reopened = new_editor("");
    reopened.load_named_registers(dir.path().to_owned());
    assert_eq!(
        named(&reopened, 'a'),
        Some(("λone\ttwo!\nmore\n".into(), Linewise))
    );
    assert_eq!(
        named(&reopened, 'b'),
        Some(("before-three-after".into(), Charwise))
    );
}

#[test]
fn inline_register_undo_and_redo_survive_a_write() {
    let mut editor = new_editor("word");
    press(
        &mut editor,
        "\"ayiw:reg a<Enter>Istart-<Esc>A-end<Esc>u:w<Enter>",
    );
    assert_eq!(named(&editor, 'a').unwrap().0, "start-word");
    press(&mut editor, "<C-r>:w<Enter>");
    assert_eq!(named(&editor, 'a').unwrap().0, "start-word-end");
    press(&mut editor, "u:w<Enter>");
    assert_eq!(named(&editor, 'a').unwrap().0, "start-word");
}

#[test]
fn editing_the_ring_does_not_push_cuts_into_it_or_change_named_copies() {
    let mut editor = new_editor("first\nsecond\nthird\n");
    press(
        &mut editor,
        "yyj\"ayyjyy:reg 012<Enter>Inew-<Esc>j0xjA!<Esc>:w<Enter>",
    );
    assert_eq!(
        editor
            .clipboard_ring
            .entries()
            .iter()
            .map(|c| clip_text(c).0)
            .collect::<Vec<_>>(),
        ["new-third\n", "econd\n", "first!\n"]
    );
    assert_eq!(named(&editor, 'a').unwrap().0, "second\n");
    press(&mut editor, "ggddjA2<Esc>:w<Enter>");
    assert_eq!(
        editor
            .clipboard_ring
            .entries()
            .iter()
            .map(|c| clip_text(c).0)
            .collect::<Vec<_>>(),
        ["econd\n", "first!2\n"]
    );
}

#[test]
fn open_below_and_above_allocate_free_registers_around_whole_values() {
    let mut editor = new_editor("one\ntwo\n");
    press(
        &mut editor,
        "\"a2yy:reg<Enter>jjoβ<Enter>second<Esc>Othird<Esc>",
    );
    assert_eq!(
        editor.active_document().buffer().to_string(),
        "one\ntwo\none\ntwo\nthird\nβ\nsecond\nreg"
    );
    assert!(named(&editor, 'b').is_none());
    press(&mut editor, ":w<Enter>");
    assert_eq!(named(&editor, 'a').unwrap().0, "one\ntwo\n");
    assert_eq!(named(&editor, 'b').unwrap().0, "β\nsecond");
    assert_eq!(named(&editor, 'c').unwrap().0, "third");
    assert_eq!(named(&editor, 'd'), None);
    assert_eq!(ring_top(&editor).as_deref(), Some("one\ntwo\n"));
}

#[test]
fn opening_at_both_ends_keeps_the_command_register_separate() {
    let mut editor = new_editor("");
    press(&mut editor, ":reg<Enter>Ofirst<Esc>joafter<Esc>");
    assert_eq!(
        editor.active_document().buffer().to_string(),
        "first\nreg\nafter"
    );
    press(&mut editor, ":w<Enter>");
    assert_eq!(named(&editor, 'a').unwrap().0, "first");
    assert_eq!(named(&editor, 'b').unwrap().0, "after");
}

#[test]
fn enter_in_an_existing_register_inserts_a_literal_newline() {
    let mut editor = new_editor("value");
    press(&mut editor, "\"ayiw:reg<Enter>jA<Enter>next<Esc>:w<Enter>");
    assert_eq!(named(&editor, 'a').unwrap().0, "value\nnext");
    assert_eq!(named(&editor, 'b'), None);
}

#[test]
fn undoing_a_new_register_releases_its_name_and_redo_restores_its_label() {
    let mut editor = new_editor("");
    press(&mut editor, ":reg<Enter>oone<Esc>otwo<Esc>u<C-r>:w<Enter>");
    assert_eq!(named(&editor, 'a').unwrap().0, "one");
    assert_eq!(named(&editor, 'b').unwrap().0, "two");
    press(&mut editor, "oother<Esc>uOreplaced<Esc>:w<Enter>");
    assert_eq!(named(&editor, 'c').unwrap().0, "replaced");
    assert_eq!(named(&editor, 'd'), None);
    press(&mut editor, "u:w<Enter>");
    assert_eq!(named(&editor, 'c'), None);
    assert_eq!(named(&editor, 'b').unwrap().0, "two");
}

#[test]
fn full_registers_refuse_new_rows_without_inserting_repeat_text() {
    let mut editor = new_editor("seed");
    for name in 'a'..='y' {
        press(&mut editor, &format!("\"{name}yiw"));
    }
    press(&mut editor, ":reg<Enter>oend<Esc>:w<Enter>");
    assert_eq!(named(&editor, 'z').unwrap().0, "end");
    let before = editor.active_document().buffer().to_string();
    for key in ["o", "O", "."] {
        press(&mut editor, key);
        assert_eq!(editor.current_mode, crate::mode::Mode::Normal);
        assert_eq!(
            editor.active_document().buffer().to_string(),
            before,
            "{key}"
        );
        assert!(!editor.active_document().is_dirty());
    }
    assert!(notifications(&editor)
        .iter()
        .any(|m| m == "All named registers are in use"));
}

#[test]
fn create_a_second_register_beside_an_existing_one() {
    let mut editor = new_editor("first\n");
    press(&mut editor, "\"ayy:reg ab<Enter>jIsecond<Esc>:w<Enter>");
    assert_eq!(named(&editor, 'a').unwrap().0, "first\n");
    assert_eq!(named(&editor, 'b').unwrap().0, "second");
}

#[test]
fn register_filter_creates_empty_named_slots_and_emptying_one_clears_it() {
    let mut editor = new_editor("");
    press(&mut editor, ":reg z<Enter>Afresh<Esc>:w<Enter>");
    assert_eq!(named(&editor, 'z').unwrap().0, "fresh");
    press(&mut editor, "dd:w<Enter>");
    assert_eq!(named(&editor, 'z'), None);
}

#[test]
fn a_dirty_register_buffer_survives_refresh_and_rejects_stale_writes() {
    let mut editor = new_editor("one\ntwo\n");
    let source = editor.active_document_id();
    press(&mut editor, "\"ayy:reg a<Enter>A!<Esc>");
    editor.focus_document(source).unwrap();
    press(&mut editor, "j\"ayy:reg b<Enter>");
    assert_eq!(editor.active_document().buffer().to_string(), "one!");
    press(&mut editor, ":e<Enter>");
    assert_eq!(editor.active_document().buffer().to_string(), "one!");
    press(&mut editor, "<Esc>:w<Enter>");
    assert_eq!(named(&editor, 'a').unwrap().0, "two\n");
    assert_eq!(editor.active_document().buffer().to_string(), "one!");
    assert!(editor.active_document().is_dirty());
    assert!(
        notifications(&editor)
            .iter()
            .any(|m| m.contains("Register a changed")),
        "{:?}",
        notifications(&editor)
    );
    press(&mut editor, "<Esc>:e!<Enter>");
    assert_eq!(editor.active_document().buffer().to_string(), "two");
    assert!(!editor.active_document().is_dirty());
}

#[test]
fn register_write_validates_the_whole_buffer_before_applying_edits() {
    let mut editor = new_editor("abc");
    press(
        &mut editor,
        "\"ayiw:reg a:<Enter>A!<Esc>jIbad<Esc>:w<Enter>",
    );
    assert_eq!(named(&editor, 'a').unwrap().0, "abc");
    assert!(editor.active_document().is_dirty());
    assert!(notifications(&editor)
        .iter()
        .any(|m| m.contains("Register : is read-only")));
}

#[test]
fn failed_register_write_preserves_the_edit_for_retry() {
    let mut editor = new_editor("test");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("registers");
    editor.load_named_registers(path.clone());
    press(&mut editor, ":reg a<Enter>Ivalue<Esc>");
    std::fs::write(&path, "blocked").unwrap();
    press(&mut editor, ":w<Enter>");
    assert!(editor.active_document().is_dirty());
    assert!(named(&editor, 'a').is_none());
    std::fs::remove_file(&path).unwrap();
    press(&mut editor, ":w<Enter>");
    assert_eq!(named(&editor, 'a').unwrap().0, "value");
    assert!(!editor.active_document().is_dirty());
}

#[test]
fn ctrl_r_types_a_register_into_insert_mode_and_dot_repeats_it() {
    assert_eq!(text_after("abc", "\"ayiwA <C-r>a<Esc>"), "abc abc");
    assert_eq!(text_after("abc", "\"ayiwA <C-r>a<Esc>."), "abc abc abc");
    assert_eq!(text_after("abc", "yiwA-<C-r>\"<Esc>"), "abc-abc");
}

#[test]
fn ctrl_r_appends_a_register_to_the_command_line_without_newlines() {
    for (keys, want) in [(":<C-r>a", "noh"), ("yy/<C-r>\"", "noh")] {
        let mut editor = new_editor("noh\n");
        press(&mut editor, "\"ayiw");
        press(&mut editor, keys);
        assert_eq!(editor.state.command_line, want, "{keys}");
    }
}

#[test]
fn ctrl_r_with_an_empty_register_inserts_nothing() {
    let mut editor = new_editor("abc");
    press(&mut editor, "i<C-r>b<Esc>");
    assert_eq!(editor.active_document().buffer().to_string(), "abc");
    assert!(notifications(&editor).contains(&"Register b is empty".to_string()));
}

#[test]
fn putting_an_empty_register_changes_nothing() {
    for (keys, name) in [("\"bp", 'b'), ("\"_p", '_'), ("\"9p", '9'), ("\".p", '.')] {
        let mut editor = new_editor("one");
        press(&mut editor, keys);
        assert_eq!(
            editor.active_document().buffer().to_string(),
            "one",
            "{keys}"
        );
        assert!(
            notifications(&editor).contains(&format!("Register {name} is empty")),
            "{keys}: {:?}",
            notifications(&editor)
        );
    }
}

#[test]
fn capital_y_yanks_to_line_end_without_moving_or_editing() {
    for keys in ["Y", "y$"] {
        let mut editor = new_editor("one two\nthree\n");
        press(&mut editor, &format!("w\"a{keys}"));
        assert_eq!(
            named(&editor, 'a'),
            Some(("two".into(), crate::wrap::RangeKind::Charwise))
        );
        assert_eq!(ring_top(&editor).as_deref(), Some("two"));
        assert_eq!(editor.active_document().buffer().cursor(), 4);
        assert_eq!(
            editor.active_document().buffer().to_string(),
            "one two\nthree\n"
        );
        assert_eq!(editor.current_mode, crate::mode::Mode::Normal);
    }
}

#[test]
fn change_to_line_end_yanks_what_it_removes() {
    let mut editor = new_editor("one two\nthree");
    press(&mut editor, "wCX<Esc>");
    assert_eq!(
        editor.active_document().buffer().to_string(),
        "one X\nthree"
    );
    assert_eq!(ring_top(&editor).as_deref(), Some("two"));

    let mut editor = new_editor("one two\nthree");
    press(&mut editor, "w\"bCX<Esc>");
    assert_eq!(named(&editor, 'b').unwrap().0, "two");
}

#[test]
fn the_register_applies_to_one_command_only() {
    let mut editor = new_editor("one two");
    press(&mut editor, "\"axx");
    assert_eq!(named(&editor, 'a').unwrap().0, "o");
    assert_eq!(ring_top(&editor).as_deref(), Some("n"));
}

#[test]
fn the_black_hole_register_leaves_the_ring_and_ghosts_alone() {
    let mut editor = new_editor("one\ntwo\n");
    editor
        .set_option(
            "ghostcut",
            Some("true"),
            crate::command_line::settings::resolver::OptionScope::Global,
        )
        .unwrap();
    press(&mut editor, "yy\"_dd");
    assert_eq!(editor.active_document().buffer().to_string(), "two\n");
    assert_eq!(ring_top(&editor).as_deref(), Some("one\n"));
    assert_eq!(editor.clipboard_ring.len(), 1);
    assert_eq!(editor.active_document().ghost_count(), 0);
}

#[test]
fn unnamed_and_zero_registers_yank_like_no_register() {
    for keys in ["\"\"yy", "\"0yy"] {
        let mut editor = new_editor("one\n");
        press(&mut editor, keys);
        assert_eq!(ring_top(&editor).as_deref(), Some("one\n"), "{keys}");
        assert!((0..26).all(|slot| editor.registers.named.get(slot).is_none()));
    }
}

#[test]
fn writing_to_a_read_only_register_is_refused_without_editing() {
    for (keys, name) in [
        ("\"3dd", '3'),
        ("\".x", '.'),
        ("\":yy", ':'),
        ("\"/dw", '/'),
    ] {
        let mut editor = new_editor("one\ntwo\n");
        press(&mut editor, keys);
        assert_eq!(
            editor.active_document().buffer().to_string(),
            "one\ntwo\n",
            "{keys}"
        );
        assert!(editor.clipboard_ring.most_recent().is_none(), "{keys}");
        assert!(
            notifications(&editor).contains(&format!("Register {name} is read-only")),
            "{keys}: {:?}",
            notifications(&editor)
        );
    }
}

#[test]
fn counts_before_and_after_a_register_multiply() {
    assert_eq!(text_after("abcdefghij", "2\"a3x"), "ghij");
    assert_eq!(text_after("abcdefghij", "\"a3x"), "defghij");
    assert_eq!(text_after("abcdefghij", "3\"ax"), "defghij");
}

#[test]
fn an_unknown_register_is_reported_and_the_next_command_runs_normally() {
    let mut editor = new_editor("abc");
    press(&mut editor, "\"*x");
    assert_eq!(editor.active_document().buffer().to_string(), "bc");
    assert!(
        notifications(&editor)
            .iter()
            .any(|m| m == "No register named *"),
        "{:?}",
        notifications(&editor)
    );
}

#[test]
fn unset_mark_jumps_consume_the_count_and_register() {
    for keys in ["\"Ax", "3\"a2\"Ax", "3\"a2`Ax", "3`ax"] {
        let mut editor = new_editor("abcdef");
        press(&mut editor, keys);
        assert_eq!(
            editor.active_document().buffer().to_string(),
            "bcdef",
            "{keys}"
        );
        assert_eq!(named(&editor, 'a'), None, "{keys}");
        assert!(
            notifications(&editor)
                .iter()
                .any(|m| m == "Mark A is not set"),
            "{keys}"
        );
    }
}

#[test]
fn lowercase_mark_input_replaces_the_uppercase_mark_without_touching_text_registers() {
    let mut editor = new_editor("first\nsecond");
    press(&mut editor, "\"ayiw'Aj$3'agg`A");
    assert_eq!(editor.active_document().buffer().cursor(), 11);
    assert_eq!(named(&editor, 'a').unwrap().0, "first");
    assert!(notifications(&editor).is_empty());
}

#[test]
fn invalid_mark_names_do_not_become_commands_or_counts() {
    for keys in ["'2x", "`2x", "'Éx", "`'x"] {
        let mut editor = new_editor("abcdef");
        press(&mut editor, keys);
        assert_eq!(
            editor.active_document().buffer().to_string(),
            "bcdef",
            "{keys}"
        );
        assert!(
            notifications(&editor)
                .iter()
                .any(|m| m == "Mark names must be A-Z"),
            "{keys}"
        );
    }
}

#[test]
fn escape_cancels_mark_input_and_discards_register_and_count() {
    for keys in ["3\"a2'<Esc>x", "3\"a2`<Esc>x"] {
        let mut editor = new_editor("abcdef");
        press(&mut editor, keys);
        assert_eq!(
            editor.active_document().buffer().to_string(),
            "bcdef",
            "{keys}"
        );
        assert_eq!(named(&editor, 'a'), None, "{keys}");
        assert!(notifications(&editor).is_empty(), "{keys}");
    }
}

#[test]
fn uppercase_register_names_outside_normal_mode_do_not_jump() {
    for keys in ["i<C-r>A<Esc>", "v\"A<Esc>", "d\"A"] {
        let mut editor = new_editor("abc");
        press(&mut editor, keys);
        assert!(
            notifications(&editor)
                .iter()
                .any(|m| m == "No register named A"),
            "{keys}"
        );
    }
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
