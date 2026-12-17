use super::common::*;
use super::*;
use crate::document::ops::{ContentKind, CursorCause, Edit, EditSource};
use crate::document::DocumentId;
use crate::test_utils::MockTerminal;

#[path = "plugin_layout_tests.rs"]
mod layout_tests;

fn lua_editor(text: &str) -> Editor<MockTerminal> {
    let mut editor = create_editor();
    load_text(&mut editor, text);
    editor.plugin_host.mark_lua_used();
    editor.update_lua_state();
    editor
}

fn lua_ok<T: crate::term::TerminalBackend>(editor: &Editor<T>, code: &str) {
    let err = editor.plugin_host.lua_exec(code);
    assert!(err.is_none(), "{err:?}");
}

#[test]
fn mode_changed_handler_can_start_an_operator() {
    use crate::action::{Action, EditorAction, Motion};
    use crate::mode::Mode;

    let mut editor = lua_editor("one two\n");
    lua_ok(
        &editor,
        "rift.event.on('ModeChanged', function(ev) \
           if ev.from == 'insert' and ev.to == 'normal' then \
             rift.action.run('operator:delete') \
           end \
         end)",
    );
    editor.set_mode(Mode::Insert);
    editor.set_mode(Mode::Normal);
    editor.handle_action(&Action::Editor(EditorAction::Move(Motion::NextWord)));

    assert_eq!(editor.active_document().buffer().to_string(), "two\n");
}

#[test]
fn mode_changed_and_get_mode_use_the_same_visual_mode_name() {
    let mut editor = lua_editor("one two\n");
    lua_ok(
        &editor,
        "rift.event.on('ModeChanged', function(ev) \
           _G.mode_names = ev.from .. ':' .. ev.to .. ':' .. rift.mode.get() \
         end)",
    );

    editor.set_mode(crate::mode::Mode::VisualLine);

    lua_ok(
        &editor,
        "assert(_G.mode_names == 'normal:visual_line:visual_line', _G.mode_names)",
    );
}

#[test]
fn global_setting_change_reaches_get_option() {
    let mut editor = lua_editor("hello\n");
    lua_ok(&editor, "assert(rift.opt.get('clipboard.size') ~= 42)");

    editor.execute_command_line("set clipboard.size 42");
    editor.update_lua_state();

    lua_ok(&editor, "assert(rift.opt.get('clipboard.size') == 42)");
}

#[test]
fn dropped_highlight_write_is_restored_on_next_sync() {
    let mut editor = lua_editor("hello\n");
    lua_ok(
        &editor,
        "rift.highlight.set('SyncProbe', { fg = '#ff0000' }) \
         assert(rift.highlight.get('SyncProbe') ~= nil)",
    );
    let _ = editor.plugin_host.drain_mutation_envelopes().count();

    editor.update_lua_state();

    lua_ok(&editor, "assert(rift.highlight.get('SyncProbe') == nil)");
}

#[test]
fn document_options_follow_setlocal_and_the_active_buffer() {
    let mut editor = lua_editor("hello\n");
    editor.execute_command_line("setlocal tabwidth 8");
    editor.update_lua_state();
    lua_ok(&editor, "assert(rift.opt.get('tab_width') == 8)");

    lua_ok(
        &editor,
        "rift.buf.create({ scratch = true, name = 'other', lines = { 'x' } })",
    );
    editor.apply_plugin_mutations();
    editor.update_lua_state();

    lua_ok(&editor, "assert(rift.opt.get('tab_width') == 4)");
}

fn notification_count(editor: &Editor<MockTerminal>, message: &str) -> usize {
    editor
        .state
        .notifications
        .iter_active()
        .filter(|n| n.message == message)
        .count()
}

#[test]
fn mutations_that_keep_requeuing_stop_at_the_round_cap() {
    let mut editor = lua_editor("hello\n");
    lua_ok(
        &editor,
        "rift.event.on('BufOpen', function() rift.buf.create({ scratch = true, name = 'loop', lines = { 'x' } }) end) \
         rift.buf.create({ scratch = true, name = 'loop', lines = { 'x' } })",
    );

    editor.apply_plugin_mutations();

    assert!(editor.document_manager.documents_iter().count() <= 17);
    assert!(editor.plugin_host.has_queued_mutations());
    assert_eq!(
        notification_count(
            &editor,
            "plugin mutations kept re-queuing; stopped after 16 rounds"
        ),
        1
    );
}

#[test]
fn write_and_quit_saves_the_changes_made_by_the_pre_save_hook() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("probe.txt");
    std::fs::write(&path, "saved\n").unwrap();
    let mut editor = lua_editor("");
    open_and_load(&mut editor, &path);
    lua_ok(
        &editor,
        "rift.event.on('BufSavePre', function() rift.buf():append({ 'hook' }) end)",
    );

    editor.execute_command_line("wq");
    drain_jobs(&mut editor);

    assert!(std::fs::read_to_string(&path)
        .unwrap()
        .lines()
        .any(|line| line == "hook"));
}

#[test]
fn buf_save_pre_reads_the_edit_made_before_write() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("probe.txt");
    std::fs::write(&path, "saved\n").unwrap();
    let mut editor = lua_editor("");
    open_and_load(&mut editor, &path);
    lua_ok(
        &editor,
        "rift.event.on('BufSavePre', function() _G.seen = rift.buf():lines(1, 1)[1] end)",
    );
    let doc = editor.active_document();
    let text = format!("unsaved {}", doc.buffer());
    doc.replace_content(&text, crate::document::ops::ContentKind::Render);

    editor.execute_command_line("w");
    drain_jobs(&mut editor);

    lua_ok(
        &editor,
        "assert(_G.seen == 'unsaved saved', tostring(_G.seen))",
    );
}

#[test]
fn opening_a_file_raises_buf_enter() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("other.txt");
    std::fs::write(&path, "other\n").unwrap();
    let mut editor = lua_editor("hello\n");
    lua_ok(
        &editor,
        "rift.event.on('BufEnter', function(ev) _G.entered = ev.buf end)",
    );

    open_and_load(&mut editor, &path);

    let opened = editor.active_document_id().get();
    lua_ok(
        &editor,
        &format!("assert(_G.entered.id == {opened}, tostring(_G.entered))"),
    );
}

#[test]
fn buf_open_after_a_file_load_carries_the_filetype() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.rs");
    std::fs::write(&path, "fn main() {}\n").unwrap();
    let mut editor = lua_editor("");
    lua_ok(
        &editor,
        "rift.event.on('BufOpen', function(ev) _G.ft = ev.filetype end)",
    );

    open_and_load(&mut editor, &path);
    let _ = editor.update_and_render();

    lua_ok(&editor, "assert(_G.ft == 'rust', tostring(_G.ft))");
}

#[test]
fn opening_the_explorer_raises_buf_open_for_its_buffers() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "a\n").unwrap();
    let mut editor = lua_editor("hello\n");
    lua_ok(
        &editor,
        "_G.opened = {} rift.event.on('BufOpen', function(ev) table.insert(_G.opened, ev.buf) end)",
    );

    editor.open_explorer(dir.path().to_path_buf());
    let _ = editor.update_and_render();

    let dir_buf = editor.panel_layout.as_ref().unwrap().dir_doc_id.get();
    lua_ok(
        &editor,
        &format!(
            "local found = false \
             for _, b in ipairs(_G.opened) do if b.id == {dir_buf} then found = true end end \
             assert(found, #_G.opened)"
        ),
    );
}

fn editor_with_two_buffers() -> (Editor<MockTerminal>, u64, u64) {
    let mut editor = lua_editor("first");
    let first = editor.active_document_id().get();
    lua_ok(
        &editor,
        "rift.buf.create({ scratch = true, name = 'second', lines = { 'second' } })",
    );
    editor.apply_plugin_mutations();
    let second = editor.active_document_id().get();
    assert_ne!(first, second);
    editor.update_lua_state();
    (editor, first, second)
}

fn drop_queued_writes(editor: &mut Editor<MockTerminal>) {
    let _ = editor.plugin_host.drain_mutation_envelopes().count();
    editor.update_lua_state();
}

fn sync_applied_writes(editor: &mut Editor<MockTerminal>) {
    editor.apply_plugin_mutations();
    editor.update_lua_state();
}

#[test]
fn set_option_reads_back_in_the_same_call() {
    let mut editor = lua_editor("hello\n");
    let reads = "assert(rift.opt.get('tab_width') == 7 and rift.opt.get('tab_width') == 7) \
                 assert(rift.opt.get('clipboard.size') == 42)";
    lua_ok(
        &editor,
        &format!("rift.opt.set('tab_width', 7) rift.opt.set('clipboard.size', 42) {reads}"),
    );

    sync_applied_writes(&mut editor);

    lua_ok(&editor, reads);
}

#[test]
fn unapplied_set_option_is_replaced_on_next_sync() {
    let mut editor = lua_editor("hello\n");
    lua_ok(
        &editor,
        "rift.opt.set('tab_width', 7) rift.opt.set('clipboard.size', 42)",
    );

    drop_queued_writes(&mut editor);

    lua_ok(
        &editor,
        "assert(rift.opt.get('tab_width') == 4) \
         assert(rift.opt.get('clipboard.size') ~= 42)",
    );
}

#[test]
fn editing_a_background_buffer_resends_only_that_buffer() {
    let (mut editor, first, second) = editor_with_two_buffers();
    editor
        .document_manager
        .get_document_mut(crate::document::DocumentId::new(first))
        .unwrap()
        .replace_content("x", crate::document::ops::ContentKind::Render);

    let updates = editor.lua_buf_snapshots().unwrap();

    let update = |id: u64| &updates.iter().find(|(doc, _)| *doc == id).unwrap().1;
    assert!(update(first).text.is_some());
    let untouched = update(second);
    assert!(untouched.text.is_none());
    assert!(untouched.meta.is_none());
    assert!(untouched.options.is_none());
    assert!(untouched.annotations.is_none());
}

#[test]
fn ghost_preview_is_painted_without_reaching_plugin_callbacks() {
    use crate::action::{Action, EditorAction, Motion, OperatorType};

    let mut editor = lua_editor("red blue\n");
    lua_ok(
        &editor,
        "rift.event.on('TextChanged', function(ev) _G.seen = rift.buf():lines(1, 1)[1] end)",
    );
    editor.handle_action(&Action::Editor(EditorAction::Operator(
        OperatorType::Delete,
    )));
    editor.handle_action(&Action::Editor(EditorAction::Move(Motion::NextWord)));
    assert_eq!(editor.active_document().ghost_count(), 1);

    let screen = render_ascii(&mut editor);

    assert!(screen.contains("red blue"), "{screen}");
    assert_eq!(editor.active_document().buffer().to_string(), "blue\n");
    lua_ok(&editor, "assert(_G.seen == 'blue', tostring(_G.seen))");
}

#[test]
fn window_handles_report_exactly_one_current_window_after_a_split() {
    let mut editor = lua_editor("one\n");
    do_vsplit(&mut editor);
    editor.plugin_host.mark_lua_used();
    editor.update_lua_state();
    lua_ok(&editor, "assert(#rift.win.list() == 2)");
    lua_ok(
        &editor,
        "local ws = rift.win.list() assert(ws[1] ~= ws[2]) \
         assert(ws[1]:info().current ~= ws[2]:info().current)",
    );
}

#[test]
fn visual_selection_reports_a_char_region_with_anchor_and_head() {
    use crate::action::{Action, EditorAction, Motion};

    let mut editor = lua_editor("one two\n");
    editor.handle_action(&Action::Editor(EditorAction::EnterVisualChar));
    editor.handle_action(&Action::Editor(EditorAction::Move(Motion::NextWord)));
    editor.update_lua_state();

    lua_ok(
        &editor,
        "local s = rift.buf():selection() assert(#s == 1, #s) \
         assert(s[1].kind == 'char', s[1].kind) \
         assert(s[1].anchor.row == 1 and s[1].anchor.col == 0) \
         assert(s[1].head.row == 1 and s[1].head.col == 4, s[1].head.col)",
    );
}

#[test]
fn selection_is_empty_outside_visual_modes() {
    let editor = lua_editor("one two\n");
    lua_ok(&editor, "assert(#rift.buf():selection() == 0)");
}

#[test]
fn set_selection_is_read_back_and_banked_in_the_document() {
    let mut editor = lua_editor("one two\n");
    lua_ok(
        &editor,
        "local b = rift.buf() \
         b:set_selection({ \
           { anchor = { row = 1, col = 0 }, head = { row = 1, col = 2 } }, \
           { anchor = { row = 1, col = 4 }, head = { row = 1, col = 6 }, kind = 'char' }, \
         }) \
         local t = b:selection_text() \
         assert(#t == 2 and t[1] == 'one' and t[2] == 'two', table.concat(t, '|'))",
    );
    editor.apply_plugin_mutations();

    assert_eq!(editor.active_document().selections().regions.len(), 2);
}

#[test]
fn set_selection_rejects_positions_outside_the_buffer_and_reads_block_text() {
    let editor = lua_editor("one two\nshort\nabcde\n");
    lua_ok(
        &editor,
        "local ok, err = pcall(function() \
           rift.buf():set_selection({ { anchor = { row = 5, col = 0 }, head = { row = 5, col = 0 } } }) \
         end) \
         assert(not ok and tostring(err):find('position out of range'), tostring(err))",
    );
    lua_ok(
        &editor,
        "local b = rift.buf() \
         b:set_selection({ { anchor = { row = 1, col = 0 }, head = { row = 1, col = 2 }, kind = 'block' } }) \
         local t = b:selection_text() \
         assert(#t == 1 and t[1] == 'one') \
         b:set_selection({ { anchor = { row = 3, col = 3 }, head = { row = 1, col = 1 }, kind = 'block' } }) \
         t = b:selection_text() \
         assert(#t == 1 and t[1] == 'ne \\nhor\\nbcd', t[1])",
    );
}

#[test]
fn mode_set_enters_each_spec_mode_after_apply() {
    for (name, mode) in [
        ("insert", crate::mode::Mode::Insert),
        ("visual", crate::mode::Mode::Visual),
        ("visual_line", crate::mode::Mode::VisualLine),
        ("visual_block", crate::mode::Mode::VisualBlock),
        ("replace", crate::mode::Mode::Replace),
    ] {
        let mut editor = lua_editor("one two\n");
        lua_ok(&editor, &format!("rift.mode.set('{name}')"));
        assert_eq!(editor.mode(), crate::mode::Mode::Normal, "queued: {name}");
        editor.apply_plugin_mutations();
        assert_eq!(editor.mode(), mode, "{name}");
        editor.update_lua_state();
        lua_ok(
            &editor,
            &format!("assert(rift.mode.get() == '{name}', rift.mode.get())"),
        );
    }
}

#[test]
fn mode_set_visual_keeps_the_cursor_as_the_anchor() {
    let mut editor = lua_editor("one two\n");
    lua_ok(&editor, "rift.mode.set('visual')");
    editor.apply_plugin_mutations();
    editor.update_lua_state();

    lua_ok(
        &editor,
        "local s = rift.buf():selection() assert(#s == 1, #s) \
         assert(s[1].anchor.row == 1 and s[1].anchor.col == 0) \
         assert(s[1].head.row == 1 and s[1].head.col == 0)",
    );
}

#[test]
fn mode_set_rejects_unenterable_and_unknown_names() {
    let editor = lua_editor("one\n");
    lua_ok(
        &editor,
        "local ok, err = pcall(rift.mode.set, 'operator_pending') \
         assert(not ok and tostring(err):find('operator_pending'), tostring(err)) \
         ok, err = pcall(rift.mode.set, 'rename') \
         assert(not ok and tostring(err):find('rename cannot be entered'), tostring(err)) \
         ok, err = pcall(rift.mode.set, 'bogus') \
         assert(not ok and tostring(err):find('unknown mode'), tostring(err))",
    );
}

#[test]
fn window_set_cursor_rejects_positions_outside_the_buffer() {
    let editor = lua_editor("one\n");
    lua_ok(
        &editor,
        "local w = rift.win() \
         local ok, err = pcall(w.set_cursor, w, { row = 9, col = 0 }) \
         assert(not ok and tostring(err):find('position out of range'), tostring(err)) \
         ok, err = pcall(w.set_cursor, w, { row = 1, col = 99 }) \
         assert(not ok and tostring(err):find('position out of range'), tostring(err))",
    );
}

#[test]
fn window_scroll_round_trips_and_moves_the_viewport() {
    let mut editor = lua_editor(&"x\n".repeat(100));
    lua_ok(
        &editor,
        "local w = rift.win() w:set_scroll(11, 2) \
         local top, left = w:scroll() assert(top == 11 and left == 2, top .. ':' .. left)",
    );
    editor.apply_plugin_mutations();
    assert_eq!(editor.focused_viewport().top_line(), 10);
    assert_eq!(editor.focused_viewport().left_col(), 2);

    editor.update_lua_state();
    lua_ok(
        &editor,
        "local w = rift.win() local top, left = w:scroll() \
         assert(top == 11 and left == 2, top .. ':' .. left) \
         assert(w:info().top == 11 and w:info().left == 2)",
    );
}

#[test]
fn window_scroll_follows_scrolling_done_by_the_editor() {
    let mut editor = lua_editor(&"x\n".repeat(100));
    editor.update_lua_state();
    lua_ok(&editor, "assert(rift.win():scroll() == 1)");

    let focused = editor.split_tree.focused_window_id();
    editor.set_window_scroll(focused, 5, 0, 5, None);
    editor.update_lua_state();

    lua_ok(&editor, "assert(rift.win():scroll() == 6)");
}

#[test]
fn window_set_scroll_rejects_rows_outside_the_buffer_and_negative_columns() {
    let editor = lua_editor(&"x\n".repeat(10));
    lua_ok(
        &editor,
        "local w = rift.win() \
         for _, args in ipairs({ { 0, 0 }, { -1, 0 }, { 1000, 0 }, { 1, -1 } }) do \
           local ok, err = pcall(w.set_scroll, w, args[1], args[2]) \
           assert(not ok and tostring(err):find('scroll out of range'), tostring(err)) \
         end",
    );
}

#[test]
fn window_set_scroll_targets_the_given_window_in_a_split() {
    let mut editor = lua_editor(&"x\n".repeat(100));
    do_vsplit(&mut editor);
    editor.plugin_host.mark_lua_used();
    editor.update_lua_state();
    lua_ok(
        &editor,
        "local cur = rift.win() \
         local other for _, w in ipairs(rift.win.list()) do if w ~= cur then other = w end end \
         other:set_scroll(31, 0)",
    );
    editor.apply_plugin_mutations();
    editor.update_lua_state();

    lua_ok(
        &editor,
        "local cur = rift.win() \
         local other for _, w in ipairs(rift.win.list()) do if w ~= cur then other = w end end \
         assert(other:scroll() == 31, other:scroll()) \
         assert(cur:scroll() == 1, cur:scroll())",
    );
}

#[test]
fn window_visible_range_is_bounded_by_the_viewport_and_the_buffer() {
    let editor = lua_editor(&"x\n".repeat(100));
    editor.update_lua_state();
    let rows = editor.focused_viewport().visible_rows().saturating_sub(1);
    lua_ok(
        &editor,
        &format!(
            "local first, last = rift.win():visible_range() \
             assert(first == 1 and last == {rows}, first .. ':' .. last)"
        ),
    );

    lua_ok(
        &editor,
        "local w = rift.win() w:set_scroll(100, 0) \
         local first, last = w:visible_range() \
         assert(first == 100 and last == w:buf():info().line_count, first .. ':' .. last)",
    );
}

#[test]
fn window_cursor_write_keeps_same_buffer_windows_independent() {
    let mut editor = lua_editor("one two\n");
    do_vsplit(&mut editor);
    editor.update_lua_state();
    lua_ok(
        &editor,
        "local current = rift.win() \
         for _, w in ipairs(rift.win.list()) do \
           if w ~= current then \
             w:set_cursor({row = 1, col = 4}) \
             assert(w:cursor().col == 4) \
             assert(current:cursor().col == 0) \
           end \
         end",
    );
    editor.apply_plugin_mutations();
    editor.update_lua_state();
    lua_ok(
        &editor,
        "local current = rift.win() \
         for _, w in ipairs(rift.win.list()) do \
           if w ~= current then \
             assert(w:cursor().col == 4) \
             assert(current:cursor().col == 0) \
           end \
         end",
    );
}

#[test]
fn window_visible_range_accounts_for_wrapped_rows() {
    let mut editor = create_editor_sized(8, 20);
    editor
        .set_option(
            "editor.soft_wrap",
            Some("true"),
            crate::command_line::settings::resolver::OptionScope::Global,
        )
        .unwrap();
    editor
        .active_document()
        .set_option("number", Some("false"))
        .unwrap();
    load_text(&mut editor, &format!("{}\ntail", "a".repeat(1000)));
    editor.plugin_host.mark_lua_used();
    editor.update_and_render().unwrap();
    editor.update_lua_state();
    lua_ok(
        &editor,
        "local w = rift.win() local first, last = w:visible_range() \
         assert(first == 1 and last == 1, first .. ':' .. last) \
         local p = w:screen_pos({row = 1, col = 25}) \
         assert(p.row == 2 and p.col == 5, p.row .. ':' .. p.col) \
         w:set_scroll(2, 0) \
         first, last = w:visible_range() \
         assert(first == 2 and last == 2, first .. ':' .. last)",
    );
}

#[test]
fn window_screen_pos_uses_display_cells_and_rejects_invalid_positions() {
    let mut editor = create_editor_sized(8, 20);
    editor
        .active_document()
        .set_option("number", Some("false"))
        .unwrap();
    editor
        .active_document()
        .set_option("tabwidth", Some("4"))
        .unwrap();
    load_text(&mut editor, &format!("a\t界x\n{}", "line\n".repeat(30)));
    editor.plugin_host.mark_lua_used();
    editor.update_and_render().unwrap();
    editor.update_lua_state();
    lua_ok(
        &editor,
        "local w = rift.win() \
         local p = w:screen_pos({row = 1, col = 5}) \
         assert(p.row == 1 and p.col == 6, p.row .. ':' .. p.col) \
         assert(w:screen_pos({row = 20, col = 0}) == nil) \
         local ok = pcall(w.screen_pos, w, {row = 1, col = 3}) \
         assert(not ok)",
    );
}

#[test]
fn win_navigate_moves_focus_and_rejects_invalid_directions() {
    let mut editor = lua_editor("one\n");
    do_vsplit(&mut editor);
    editor.update_lua_state();
    lua_ok(
        &editor,
        "_G.before_navigation = rift.win().id \
         assert(not pcall(rift.win.navigate, 'diagonal')) \
         assert(not pcall(rift.win.navigate, 'right', function() end)) \
         rift.win.navigate('left')",
    );
    editor.apply_plugin_mutations();
    editor.update_lua_state();
    lua_ok(&editor, "assert(rift.win().id ~= _G.before_navigation)");
}

#[test]
fn win_equalize_balances_split_window_widths() {
    let mut editor = lua_editor("one\n");
    do_vsplit(&mut editor);
    do_resize_pane(&mut editor, 8);
    editor.update_lua_state();
    lua_ok(
        &editor,
        "local w = rift.win.list() \
         _G.previous_width_difference = math.abs(w[1]:info().width - w[2]:info().width) \
         assert(_G.previous_width_difference > 1) \
         rift.win.equalize()",
    );
    editor.apply_plugin_mutations();
    editor.update_and_render().unwrap();
    editor.update_lua_state();
    lua_ok(
        &editor,
        "local w = rift.win.list() \
         local difference = math.abs(w[1]:info().width - w[2]:info().width) \
         assert(difference < _G.previous_width_difference, difference)",
    );
}

const OTHER_WINDOW: &str = "local current = rift.win() local other \
     for _, w in ipairs(rift.win.list()) do if w ~= current then other = w end end";

#[test]
fn window_focus_moves_focus_after_apply() {
    let mut editor = lua_editor("one\n");
    do_vsplit(&mut editor);
    editor.update_lua_state();
    lua_ok(
        &editor,
        &format!("{OTHER_WINDOW} _G.target = other other:focus() assert(rift.win() == current)"),
    );
    editor.apply_plugin_mutations();
    editor.update_lua_state();
    lua_ok(&editor, "assert(rift.win() == _G.target)");
}

#[test]
fn window_close_removes_the_window_and_invalidates_its_handle() {
    let mut editor = lua_editor("one\n");
    do_vsplit(&mut editor);
    editor.update_lua_state();
    lua_ok(
        &editor,
        &format!("{OTHER_WINDOW} _G.closed = other other:close()"),
    );
    editor.apply_plugin_mutations();
    editor.update_lua_state();
    lua_ok(
        &editor,
        "assert(#rift.win.list() == 1) assert(not _G.closed:is_valid()) \
         local ok, err = pcall(_G.closed.focus, _G.closed) \
         assert(not ok and tostring(err):find('is closed'), tostring(err))",
    );
}

#[test]
fn window_set_buf_shows_the_buffer_and_rejects_unknown_buffers() {
    let mut editor = lua_editor("one\n");
    lua_ok(
        &editor,
        "local b = rift.buf.create({ lines = { 'two' } }) _G.created = b \
         rift.win():set_buf(b) \
         local ok, err = pcall(rift.win().set_buf, rift.win(), 9999) \
         assert(not ok and tostring(err):find('no open buffer'), tostring(err))",
    );
    editor.apply_plugin_mutations();
    editor.update_lua_state();
    lua_ok(&editor, "assert(rift.win():buf() == _G.created)");
}

#[test]
fn window_center_scrolls_to_the_row_and_rejects_rows_outside_the_buffer() {
    let editor = lua_editor(&"x\n".repeat(100));
    editor.update_lua_state();
    lua_ok(
        &editor,
        "local w = rift.win() w:center(60) \
         local top = w:scroll() assert(top > 1 and top <= 60, top) \
         local ok, err = pcall(w.center, w, 5000) \
         assert(not ok and tostring(err):find('position out of range'), tostring(err))",
    );
}

#[test]
fn window_queued_operations_reject_callbacks_and_options() {
    let editor = lua_editor("one\n");
    lua_ok(
        &editor,
        "local w = rift.win() \
         local ok, err = pcall(w.focus, w, function() end) \
         assert(not ok and tostring(err):find('invalid arguments'), tostring(err)) \
         ok, err = pcall(w.close, w, { force = true }) \
         assert(not ok and tostring(err):find('invalid arguments'), tostring(err)) \
         ok, err = pcall(w.close, w, nil, function() end) \
         assert(not ok and tostring(err):find('invalid arguments'), tostring(err))",
    );
}

#[test]
fn window_move_swaps_the_side_the_window_is_on() {
    let mut editor = lua_editor("one\n");
    do_vsplit(&mut editor);
    editor.update_lua_state();
    lua_ok(
        &editor,
        &format!(
            "{OTHER_WINDOW} _G.cur, _G.oth = current, other \
             _G.was_right = current:info().col > other:info().col \
             current:move(_G.was_right and 'left' or 'right')"
        ),
    );
    editor.apply_plugin_mutations();
    editor.update_and_render().unwrap();
    editor.update_lua_state();
    lua_ok(
        &editor,
        "local now_right = _G.cur:info().col > _G.oth:info().col \
         assert(now_right ~= _G.was_right) \
         assert(not pcall(_G.cur.move, _G.cur, 'sideways'))",
    );
}

#[test]
fn window_exchange_swaps_two_windows_without_moving_focus() {
    let mut editor = lua_editor("one\n");
    do_vsplit(&mut editor);
    do_vsplit(&mut editor);
    editor.update_lua_state();
    lua_ok(
        &editor,
        "local current = rift.win() _G.current = current _G.others = {} \
         for _, w in ipairs(rift.win.list()) do \
           if w ~= current then table.insert(_G.others, w) end \
         end \
         _G.a, _G.b = _G.others[1], _G.others[2] \
         _G.a_was_left = _G.a:info().col < _G.b:info().col \
         _G.a:exchange(_G.b)",
    );
    editor.apply_plugin_mutations();
    editor.update_and_render().unwrap();
    editor.update_lua_state();
    lua_ok(
        &editor,
        "assert(rift.win() == _G.current) \
         assert((_G.a:info().col < _G.b:info().col) ~= _G.a_was_left)",
    );
}

#[test]
fn window_exchange_defaults_to_the_previous_window_and_rejects_closed_ones() {
    let editor = lua_editor("one\n");
    lua_ok(
        &editor,
        "local w = rift.win() \
         local ok, err = pcall(w.exchange, w) \
         assert(not ok and tostring(err):find('no previous window'), tostring(err)) \
         ok, err = pcall(w.exchange, w, 999) \
         assert(not ok and tostring(err):find('no open window'), tostring(err))",
    );
}

#[test]
fn window_resize_changes_the_requested_dimension_of_the_given_window() {
    let mut editor = lua_editor("one\n");
    do_vsplit(&mut editor);
    editor.update_lua_state();
    lua_ok(
        &editor,
        &format!(
            "{OTHER_WINDOW} _G.oth = other _G.before = other:info().width \
             other:resize({{ width = _G.before + 6 }})"
        ),
    );
    editor.apply_plugin_mutations();
    editor.update_and_render().unwrap();
    editor.update_lua_state();
    lua_ok(
        &editor,
        "assert(_G.oth:info().width > _G.before, _G.oth:info().width .. ' vs ' .. _G.before)",
    );
}

#[test]
fn window_resize_rejects_bad_options() {
    let editor = lua_editor("one\n");
    lua_ok(
        &editor,
        "local w = rift.win() \
         for _, bad in ipairs({ {}, { depth = 3 }, { width = 0 }, { height = -2 } }) do \
           assert(not pcall(w.resize, w, bad)) \
         end \
         assert(not pcall(w.resize, w, { width = 10 }, function() end), 'motion must be a table') \
         local ok, err = pcall(w.resize, w, { width = 10 }, {}, 1) \
         assert(not ok and tostring(err):find('invalid arguments'), tostring(err))",
    );
}

#[test]
fn window_split_returns_a_handle_that_works_before_and_after_apply() {
    let mut editor = lua_editor("one\n");
    editor.update_lua_state();
    lua_ok(
        &editor,
        "local n = rift.win():split({ dir = 'right' }) _G.n = n \
         assert(n:is_valid()) assert(n ~= rift.win()) \
         assert(#rift.win.list() == 2)",
    );
    editor.apply_plugin_mutations();
    editor.update_and_render().unwrap();
    editor.update_lua_state();
    lua_ok(
        &editor,
        "assert(#rift.win.list() == 2) assert(_G.n:is_valid()) \
         assert(rift.win() ~= _G.n) assert(_G.n:buf() == rift.buf())",
    );
}

#[test]
fn window_split_can_focus_the_new_window_and_show_another_buffer() {
    let mut editor = lua_editor("one\n");
    editor.update_lua_state();
    lua_ok(
        &editor,
        "_G.b = rift.buf.create({ lines = { 'two' } }) \
         _G.n = rift.win():split({ dir = 'down', buf = _G.b, focus = true })",
    );
    editor.apply_plugin_mutations();
    editor.update_and_render().unwrap();
    editor.update_lua_state();
    lua_ok(
        &editor,
        "assert(rift.win() == _G.n) assert(_G.n:buf() == _G.b)",
    );
}

#[test]
fn window_split_size_sets_the_new_window_width() {
    let mut editor = lua_editor("one\n");
    editor.update_lua_state();
    lua_ok(
        &editor,
        "_G.n = rift.win():split({ dir = 'left', size = 20 })",
    );
    editor.apply_plugin_mutations();
    editor.update_and_render().unwrap();
    editor.update_lua_state();
    lua_ok(
        &editor,
        "local width = _G.n:info().width assert(math.abs(width - 20) <= 2, width)",
    );
}

#[test]
fn window_split_fails_on_first_use_when_the_target_closes_before_apply() {
    let mut editor = lua_editor("one\n");
    do_vsplit(&mut editor);
    editor.update_lua_state();
    let focused = editor.split_tree.focused_window_id();
    let target = editor
        .split_tree
        .windows()
        .map(|(id, _)| *id)
        .find(|id| *id != focused)
        .unwrap();
    lua_ok(
        &editor,
        &format!(
            "_G.reserved = rift.win({}):split({{ dir = 'right' }})",
            target.get()
        ),
    );
    assert!(editor.close_window(target));
    editor.apply_plugin_mutations();
    editor.update_lua_state();
    lua_ok(
        &editor,
        "assert(not _G.reserved:is_valid()) \
         local ok, err = pcall(_G.reserved.info, _G.reserved) \
         assert(not ok and tostring(err):find('creation failed'), tostring(err)) \
         assert(#rift.win.list() == 1, #rift.win.list())",
    );
}

#[test]
fn window_split_reservation_survives_a_user_split_before_apply() {
    let mut editor = lua_editor("one\n");
    editor.update_lua_state();
    lua_ok(&editor, "_G.reserved = rift.win():split({ dir = 'right' })");
    do_vsplit(&mut editor);
    editor.apply_plugin_mutations();
    editor.update_lua_state();
    lua_ok(
        &editor,
        "assert(_G.reserved:is_valid()) assert(#rift.win.list() == 3) \
         assert(_G.reserved ~= rift.win())",
    );
}

#[test]
fn window_local_number_applies_to_one_window_of_a_shared_buffer() {
    let mut editor = lua_editor("one\n");
    do_vsplit(&mut editor);
    editor.update_lua_state();
    lua_ok(
        &editor,
        &format!(
            "{OTHER_WINDOW} _G.other = other \
             other:set_opt('number', false) \
             assert(other:opt('number') == false) assert(current:opt('number') == true)"
        ),
    );
    editor.apply_plugin_mutations();
    editor.update_and_render().unwrap();
    editor.update_lua_state();
    lua_ok(
        &editor,
        "assert(_G.other:opt('number') == false) assert(rift.win():opt('number') == true) \
         assert(rift.opt.get('number') == true)",
    );
    let focused = editor.split_tree.focused_window_id();
    let numbers: Vec<_> = editor
        .split_tree
        .windows()
        .map(|(id, window)| (*id == focused, window.options.number))
        .collect();
    assert!(numbers.contains(&(true, None)), "{numbers:?}");
    assert!(numbers.contains(&(false, Some(false))), "{numbers:?}");
}

#[test]
fn window_diagnostic_options_change_only_the_target_view() {
    use crate::annotations::kind::Kind;
    use crate::annotations::presentation::{Adornment, Placement, Presentation};
    use crate::annotations::value::Value;
    use crate::annotations::{Anchor, Annotation, AnnotationOwner};

    let mut editor = lua_editor("one\ntwo");
    let mut payload = Value::map();
    payload.set("tooltip", Value::Str("diagnostic bubble".to_owned()));
    editor.active_document().annotations.add(
        Annotation::new(
            Kind::new("lsp.diagnostic"),
            Anchor::Line(0),
            AnnotationOwner::Lsp,
        )
        .with_payload(payload)
        .with_presentation(
            Presentation::default()
                .with_adornment(Adornment::new("diag-marker", Placement::Trailing)),
        ),
    );
    do_vsplit(&mut editor);
    editor.update_lua_state();
    let before = render_ascii(&mut editor);
    assert_eq!(before.matches("diag-marker").count(), 2, "{before}");
    assert!(before.contains("diagnostic bubble"), "{before}");

    lua_ok(
        &editor,
        &format!(
            "{OTHER_WINDOW} _G.other = other \
             rift.opt.on_change('lspvt', function(ev) _G.changed = ev end) \
             rift.opt.set('lspvt', false, {{ scope = 'win', win = other.id }}) \
             other:set_opt('lsptip', false) \
             assert(other:opt('lsp.virtual_text') == false) \
             assert(other:opt('lsp.diagnostic_tooltip') == false) \
             assert(rift.opt.get('lsp.virtual_text', {{ scope = 'win' }}) == true) \
             assert(rift.opt.get('lsp.diagnostic_tooltip') == true) \
             local rows = rift.opt.list{{ scope = 'win', prefix = 'lsp.' }} \
             local names = {{}} \
             for _, row in ipairs(rows) do names[row.name] = row.default end \
             assert(names['lsp.virtual_text'] and names['lsp.diagnostic_tooltip'])"
        ),
    );
    editor.apply_plugin_mutations();
    let after = render_ascii(&mut editor);
    editor.update_lua_state();
    assert_eq!(after.matches("diag-marker").count(), 1, "{after}");
    assert!(after.contains("diagnostic bubble"), "{after}");

    lua_ok(
        &editor,
        "local ev = _G.changed \
         assert(ev.scope == 'win' and ev.win == _G.other and ev.buf == _G.other:buf()) \
         assert(ev.old == true and ev.new == false) \
         assert(rift.opt.get('lsp.virtual_text', { scope = 'win', win = _G.other }) == false) \
         _G.other:focus()",
    );
    editor.apply_plugin_mutations();
    let focused = render_ascii(&mut editor);
    editor.update_lua_state();
    assert!(!focused.contains("diagnostic bubble"), "{focused}");

    lua_ok(
        &editor,
        "rift.opt.reset('lsp.virtual_text', { scope = 'win' }) \
         rift.opt.reset('lsp.diagnostic_tooltip', { scope = 'win' }) \
         assert(_G.other:opt('lsp.virtual_text') == true) \
         assert(_G.other:opt('lsp.diagnostic_tooltip') == true)",
    );
    editor.apply_plugin_mutations();
    let reset = render_ascii(&mut editor);
    assert_eq!(reset.matches("diag-marker").count(), 2, "{reset}");
    assert!(reset.contains("diagnostic bubble"), "{reset}");
}

#[test]
fn plugin_defined_window_options_keep_a_value_per_window() {
    let mut editor = lua_editor("one\ntwo");
    do_vsplit(&mut editor);
    editor.update_lua_state();
    let code = [
        OTHER_WINDOW,
        "rift.opt.define{ name = 'user.margin', type = 'integer', default = 2, scope = 'win', desc = 'margin' }
         rift.opt.on_change('user.margin', function(ev) _G.changed = ev end)
         rift.opt.set('user.margin', 7, { win = other })
         assert(rift.opt.get('user.margin', { win = other }) == 7)
         assert(rift.opt.get('user.margin', { win = current }) == 2)
         assert(rift.opt.get('user.margin') == 2)
         assert(other:opt('user.margin') == 7 and current:opt('user.margin') == 2)
         local ev = _G.changed
         assert(ev.scope == 'win' and ev.win == other and ev.old == 2 and ev.new == 7)
         current:set_opt('user.margin', 4)
         assert(rift.opt.get('user.margin') == 4 and other:opt('user.margin') == 7)
         rift.opt.set('user.margin', 9, { scope = 'global' })
         assert(rift.opt.get('user.margin', { win = other }) == 7)
         assert(rift.opt.get('user.margin', { win = current }) == 4)
         rift.opt.reset('user.margin', { win = other })
         assert(rift.opt.get('user.margin', { win = other }) == 9)
         local ok, err = pcall(rift.opt.set, 'user.margin', 1, { buf = rift.buf() })
         assert(not ok and tostring(err):find('win%-local'), tostring(err))
         local rows = rift.opt.list{ scope = 'win', prefix = 'user.' }
         assert(#rows == 1 and rows[1].name == 'user.margin' and rows[1].scope == 'win')",
    ]
    .join(" ");
    lua_ok(&editor, &code);
}

#[test]
fn plugin_defined_window_option_values_are_dropped_when_the_window_closes() {
    let mut editor = lua_editor("one\ntwo");
    do_vsplit(&mut editor);
    editor.update_lua_state();
    let code = [
        OTHER_WINDOW,
        "_G.other = other
         rift.opt.define{ name = 'user.margin', type = 'integer', default = 2, scope = 'win', desc = 'margin' }
         rift.opt.set('user.margin', 7, { win = other })
         other:close()",
    ]
    .join(" ");
    lua_ok(&editor, &code);
    editor.apply_plugin_mutations();
    editor.update_lua_state();
    lua_ok(
        &editor,
        "local ok, err = pcall(rift.opt.get, 'user.margin', { win = _G.other })
         assert(not ok and tostring(err):find('no open window'), tostring(err))",
    );
}

#[test]
fn window_local_number_hides_the_line_number_gutter_when_rendered() {
    let mut editor = lua_editor("one\n");
    let before = render_ascii(&mut editor);
    assert!(
        before.lines().next().unwrap().trim_start().starts_with('1'),
        "{before}"
    );
    lua_ok(&editor, "rift.win():set_opt('number', false)");
    editor.apply_plugin_mutations();

    let after = render_ascii(&mut editor);

    assert!(
        after
            .lines()
            .next()
            .unwrap()
            .trim_start()
            .starts_with("one"),
        "{after}"
    );
}

#[test]
fn window_local_wrap_changes_how_one_window_wraps() {
    let mut editor = create_editor_sized(8, 20);
    editor
        .active_document()
        .set_option("number", Some("false"))
        .unwrap();
    load_text(&mut editor, "abcdefghijklmnopqrstuvwxyz");
    editor.plugin_host.mark_lua_used();
    editor.update_lua_state();
    let wrapped = render_ascii(&mut editor);
    assert_eq!(
        wrapped.lines().nth(1).unwrap().trim_end(),
        "uvwxyz",
        "{wrapped}"
    );

    lua_ok(
        &editor,
        "local w = rift.win() local pos = { row = 1, col = 22 } \
         assert(w:screen_pos(pos).row == 2) \
         w:set_opt('wrap', 0) \
         assert(w:opt('wrap') == 0 and w:screen_pos(pos) == nil)",
    );
    editor.apply_plugin_mutations();
    let unwrapped = render_ascii(&mut editor);

    assert_eq!(
        unwrapped.lines().nth(1).unwrap().trim_end(),
        "",
        "{unwrapped}"
    );
}

#[test]
fn window_options_reject_non_window_options_bad_values_and_closed_windows() {
    let editor = lua_editor("one\n");
    lua_ok(
        &editor,
        "local w = rift.win() \
         local ok, err = pcall(w.opt, w, 'tabwidth') \
         assert(not ok and tostring(err):find('not window%-local'), tostring(err)) \
         ok, err = pcall(w.set_opt, w, 'tabwidth', 8) \
         assert(not ok and tostring(err):find('not window%-local'), tostring(err)) \
         ok, err = pcall(w.set_opt, w, 'number', 'maybe') \
         assert(not ok and tostring(err):find('w:set_opt'), tostring(err)) \
         ok, err = pcall(w.set_opt, w, 'number', {}) \
         assert(not ok and tostring(err):find('boolean, number or string'), tostring(err))",
    );
}

#[test]
fn window_split_rejects_bad_options_and_past_the_quota() {
    let editor = lua_editor("one\n");
    editor.update_lua_state();
    lua_ok(
        &editor,
        "local w = rift.win() \
         for _, bad in ipairs({ {}, { dir = 'sideways' }, { dir = 'left', size = 0 }, \
             { dir = 'left', depth = 1 }, { dir = 'left', buf = 99999 } }) do \
           assert(not pcall(w.split, w, bad)) \
         end \
         for _ = 1, 32 do w:split({ dir = 'right' }) end \
         local ok, err = pcall(w.split, w, { dir = 'right' }) \
         assert(not ok and tostring(err):find('creation quota exceeded'), tostring(err))",
    );
}

const INSERT_AT_START: &str = "local function at(col) return { start = { row = 1, col = col }, stop = { row = 1, col = col } } end";

#[test]
fn writes_from_one_callback_form_one_undo_step() {
    let mut editor = lua_editor("one\n");
    lua_ok(
        &editor,
        &format!(
            "{INSERT_AT_START} local b = rift.buf() b:set_text(at(0), 'A') b:set_text(at(1), 'B')"
        ),
    );
    editor.apply_plugin_mutations();
    assert_eq!(editor.active_document().buffer().to_string(), "ABone\n");

    editor.do_undo(None);

    assert_eq!(editor.active_document().buffer().to_string(), "one\n");
}

#[test]
fn undo_break_starts_a_new_step_inside_one_callback() {
    let mut editor = lua_editor("one\n");
    lua_ok(
        &editor,
        &format!(
            "{INSERT_AT_START} local b = rift.buf() b:set_text(at(0), 'A') b:undo_break() b:set_text(at(1), 'B')"
        ),
    );
    editor.apply_plugin_mutations();
    assert_eq!(editor.active_document().buffer().to_string(), "ABone\n");

    editor.do_undo(None);

    assert_eq!(editor.active_document().buffer().to_string(), "Aone\n");
}

#[test]
fn buffer_undo_and_redo_replay_history_from_a_later_callback() {
    let mut editor = lua_editor("one\n");
    lua_ok(
        &editor,
        &format!("{INSERT_AT_START} rift.buf():set_text(at(0), 'A')"),
    );
    editor.apply_plugin_mutations();
    editor.update_lua_state();

    lua_ok(&editor, "rift.buf():undo()");
    editor.apply_plugin_mutations();
    assert_eq!(editor.active_document().buffer().to_string(), "one\n");
    editor.update_lua_state();

    lua_ok(&editor, "rift.buf():redo()");
    editor.apply_plugin_mutations();
    assert_eq!(editor.active_document().buffer().to_string(), "Aone\n");
}

#[test]
fn undo_after_a_write_in_the_same_callback_raises() {
    let editor = lua_editor("one\n");
    lua_ok(
        &editor,
        &format!(
            "{INSERT_AT_START} local b = rift.buf() b:set_text(at(0), 'A') \
             for _, call in ipairs({{ b.undo, b.redo }}) do \
               local ok, err = pcall(call, b) \
               assert(not ok and tostring(err):find('after a write'), tostring(err)) \
             end \
             local ok, err = pcall(b.undo_goto, b, 0) \
             assert(not ok and tostring(err):find('after a write'), tostring(err))"
        ),
    );
}

#[test]
fn buffer_history_methods_reject_bad_arguments() {
    let editor = lua_editor("one\n");
    lua_ok(
        &editor,
        "local b = rift.buf() \
         for _, bad in ipairs({ 0, -1 }) do \
           local ok, err = pcall(b.undo, b, bad) \
           assert(not ok and tostring(err):find('count out of range'), tostring(err)) \
         end \
         local ok, err = pcall(b.undo, b, 1, function() end) \
         assert(not ok and tostring(err):find('invalid arguments'), tostring(err)) \
         ok, err = pcall(b.undo_goto, b, -3) \
         assert(not ok and tostring(err):find('sequence out of range'), tostring(err))",
    );
}

#[test]
fn buffer_list_tracks_line_count_and_new_buffers() {
    let mut editor = lua_editor("one\n");
    lua_ok(
        &editor,
        "local list = rift.buf.list()
         assert(#list == 1 and list[1]:info().line_count == 2)
         _G.original = list[1]",
    );
    editor
        .active_document()
        .edit(Edit::type_text("two\nthree\n"), EditSource::User)
        .unwrap();
    editor.update_lua_state();
    lua_ok(
        &editor,
        "local b = rift.buf.list()[1]:info()
         assert(b.line_count == 4 and b.dirty)
         _G.created = rift.buf.create({ scratch = true, lines = { 'x' } })",
    );
    sync_applied_writes(&mut editor);
    lua_ok(
        &editor,
        "local list = rift.buf.list()
         assert(#list == 2 and rift.buf() == _G.created)
         for _, b in ipairs(list) do
           assert((b == _G.original and b:info().line_count == 4) or (b == _G.created and b:text() == 'x'))
         end",
    );
}

#[test]
fn buffer_var_set_by_editor_reaches_plugin() {
    let mut editor = lua_editor("hello\n");
    editor.active_document().set_var(
        "probe".to_string(),
        crate::annotations::value::Value::Str("editor".to_string()),
    );
    editor.update_lua_state();
    lua_ok(&editor, "assert(rift.buf():var('probe') == 'editor')");
}

#[test]
fn dropped_buffer_var_write_is_restored_on_next_sync() {
    let mut editor = lua_editor("hello\n");
    lua_ok(
        &editor,
        "local b = rift.buf() b:set_var('probe', 'local')
         assert(b:var('probe') == 'local')",
    );
    drop_queued_writes(&mut editor);
    lua_ok(&editor, "assert(rift.buf():var('probe') == nil)");
}

#[test]
fn registered_command_is_listed_before_any_sync() {
    let editor = lua_editor("hello\n");
    lua_ok(
        &editor,
        "rift.cmd.register('SyncProbe', function() end, { desc = 'probe' })
         for _, cmd in ipairs(rift.cmd.list()) do
           if cmd.name == 'SyncProbe' then assert(cmd.description == 'probe') return end
         end
         error('SyncProbe missing from cmd.list()')",
    );
}

#[test]
fn action_list_reports_builtin_and_buffer_kind_actions() {
    let editor = lua_editor("hello\n");
    lua_ok(
        &editor,
        "local actions = {}
         for _, a in ipairs(rift.action.list()) do actions[a.id] = a end
         local save, goto_line, select = actions['editor:save'], actions['editor:goto:line'], actions['explorer:select']
         assert(save and #save.args == 0 and save.description ~= '')
         assert(goto_line and goto_line.args[1] == 'count')
         assert(select and select.kind == 'directory')",
    );
}

#[test]
fn mutation_queued_by_a_nested_dispatch_applies_in_the_same_call() {
    let mut editor = lua_editor("hello\n");
    lua_ok(
        &editor,
        "rift.event.on('BufOpen', function(ev)
           assert(rift.win():buf() == ev.buf)
           rift.win():set_cursor({ row = 2, col = 1 })
         end)
         rift.buf.create({ scratch = true, lines = { 'aaa', 'bbb' } })",
    );
    editor.apply_plugin_mutations();
    assert_eq!(editor.active_document().buffer().cursor(), 5);
}

#[test]
fn plugin_command_reads_the_cursor_the_previous_key_moved() {
    let mut editor = lua_editor("one\ntwo\nthree\n");
    lua_ok(
        &editor,
        "rift.cmd.register('zzprobe', function() _G.seen = rift.win():cursor() end)",
    );
    feed_keys(&mut editor, "jl");
    editor.execute_command_line("zzprobe");
    lua_ok(&editor, "assert(_G.seen.row == 2 and _G.seen.col == 1)");
}

#[test]
fn mapped_function_reads_the_cursor_moved_earlier_in_the_key_sequence() {
    let mut editor = lua_editor("one\ntwo\nthree\n");
    lua_ok(
        &editor,
        "rift.map.set('normal', '<F5>', function() _G.seen = rift.win():cursor() end)",
    );
    editor.apply_plugin_mutations();
    feed_keys(&mut editor, "j<F5>");
    lua_ok(&editor, "assert(_G.seen.row == 2 and _G.seen.col == 0)");
}

fn editor_with_probe_buffer() -> Editor<MockTerminal> {
    let mut editor = lua_editor("hello\n");
    lua_ok(
        &editor,
        "rift.buf.kind_register('probe', {
           on_action = function() _G.action_text = rift.buf():line(1) end,
           on_save = function() _G.save_text = rift.buf():line(1) end,
           on_close = function() _G.close_text = rift.buf():line(1) end,
         })
         rift.buf.create({ kind = 'probe', lines = { 'first' } })",
    );
    sync_applied_writes(&mut editor);
    editor
        .active_document()
        .replace_content("edited first", ContentKind::Render);
    editor
}

#[test]
fn buffer_kind_on_action_reads_the_edited_lines() {
    let mut editor = editor_with_probe_buffer();
    editor.handle_action(&crate::action::Action::Buffer("probe:go".to_string()));
    lua_ok(
        &editor,
        "assert(_G.action_text == 'edited first', _G.action_text)",
    );
}

#[test]
fn buffer_kind_on_save_reads_the_edited_lines() {
    let mut editor = editor_with_probe_buffer();
    editor.save_buffer(editor.active_document_id(), None, false);
    lua_ok(
        &editor,
        "assert(_G.save_text == 'edited first', _G.save_text)",
    );
}

#[test]
fn buffer_kind_on_close_reads_the_edited_lines() {
    let mut editor = editor_with_probe_buffer();
    editor.execute_command_line("q!");
    lua_ok(
        &editor,
        "assert(_G.close_text == 'edited first', _G.close_text)",
    );
}

#[test]
fn special_buffer_save_brackets_the_kind_handler() {
    let mut editor = editor_with_probe_buffer();
    lua_ok(
        &editor,
        "rift.event.on('BufSavePre', function(ev)
           assert(ev.buf == rift.buf() and ev.path == nil and _G.save_text == nil)
           _G.before_save = true
         end)
         rift.event.on('BufSavePost', function(ev)
           assert(ev.buf == rift.buf() and ev.path == nil and _G.before_save)
           _G.saved_text = _G.save_text
         end)",
    );
    editor.execute_command_line("w");
    lua_ok(
        &editor,
        "assert(_G.saved_text == 'edited first', _G.saved_text)",
    );
}

#[test]
fn buf_enter_after_quit_reads_the_now_active_buffer() {
    let (mut editor, first, second) = editor_with_two_buffers();
    lua_ok(
        &editor,
        &format!(
            "rift.event.on('BufClose', function(ev)
               assert(ev.buf.id == {second} and not ev.buf:is_valid())
               rift.win():set_cursor({{ row = 1, col = 3 }})
             end)
             rift.event.on('BufEnter', function(ev)
               _G.enter_buf = rift.buf()
               _G.enter_col = rift.win():cursor().col
               assert(ev.buf == _G.enter_buf)
             end)"
        ),
    );
    editor.execute_command_line("q!");
    lua_ok(
        &editor,
        &format!("assert(_G.enter_buf.id == {first} and _G.enter_col == 3)"),
    );
}

#[test]
fn buf_enter_after_closing_a_split_reads_the_remaining_buffer() {
    let mut editor = lua_editor("first\n");
    let first = editor.active_document_id().get();
    do_vsplit(&mut editor);
    lua_ok(
        &editor,
        "rift.buf.create({ scratch = true, lines = { 'second' } })",
    );
    sync_applied_writes(&mut editor);
    lua_ok(
        &editor,
        "rift.event.on('BufEnter', function(ev)
           assert(ev.buf == rift.buf() and ev.buf == rift.win():buf())
           _G.entered, _G.line = ev.buf, rift.buf():line(1)
         end)",
    );
    editor.execute_command_line("q");
    lua_ok(
        &editor,
        &format!("assert(_G.entered.id == {first} and _G.line == 'first')"),
    );
}

#[test]
fn buf_leave_reads_the_buffer_being_left() {
    let (mut editor, first, second) = editor_with_two_buffers();
    lua_ok(
        &editor,
        "rift.event.on('BufLeave', function(ev)
           assert(ev.buf == rift.buf() and ev.buf:line() == 'second')
           _G.left, _G.next = ev.buf, ev.next
         end)",
    );
    editor.do_buffer_next();
    assert_eq!(editor.active_document_id().get(), first);
    lua_ok(
        &editor,
        &format!("assert(_G.left.id == {second} and _G.next.id == {first})"),
    );
}

const RECORD_NEW_BUFFER_IN_LIST: &str = "rift.event.on('BufOpen', function(ev)
    assert(ev.buf == rift.buf() and ev.buf:line(1) == 'x')
    for _, b in ipairs(rift.buf.list()) do
      if b == ev.buf then _G.seen = ev.kind end
    end
  end)";

#[test]
fn buf_open_from_create_buffer_sees_the_new_buffer_in_the_list() {
    let mut editor = lua_editor("hello\n");
    lua_ok(
        &editor,
        "rift.buf.kind_register('probe', { on_close = function() end })",
    );
    editor.apply_plugin_mutations();
    lua_ok(&editor, RECORD_NEW_BUFFER_IN_LIST);
    lua_ok(
        &editor,
        "rift.buf.create({ kind = 'probe', lines = { 'x' } })",
    );
    editor.apply_plugin_mutations();
    lua_ok(&editor, "assert(_G.seen == 'probe', _G.seen)");
}

#[test]
fn buf_open_from_scratch_buffer_sees_the_new_buffer_in_the_list() {
    let mut editor = lua_editor("hello\n");
    lua_ok(&editor, RECORD_NEW_BUFFER_IN_LIST);
    lua_ok(
        &editor,
        "rift.buf.create({ scratch = true, name = 'scratch', lines = { 'x' } })",
    );
    editor.apply_plugin_mutations();
    lua_ok(&editor, "assert(_G.seen == 'scratch', _G.seen)");
}

#[test]
fn editor_quit_reads_the_final_cursor() {
    let mut editor = lua_editor("one\ntwo\nthree\n");
    lua_ok(
        &editor,
        "rift.event.on('EditorQuit', function() _G.seen = rift.win():cursor() end)",
    );
    editor
        .active_document()
        .set_cursor(9, CursorCause::User)
        .unwrap();
    editor.quit(crate::editor::ops::quit::QuitRequest::Key);
    editor.run().unwrap();
    lua_ok(&editor, "assert(_G.seen.row == 3 and _G.seen.col == 1)");
}

#[test]
fn reloaded_plugin_top_level_code_reads_the_open_buffer() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("open.txt");
    std::fs::write(&path, "opened\n").unwrap();
    let plugins = tempfile::tempdir().unwrap();
    std::fs::write(
        plugins.path().join("probe.lua"),
        "local b = rift.buf() _G.loaded = b.id .. ':' .. b:line(1)",
    )
    .unwrap();
    let mut editor = create_editor();
    open_and_load(&mut editor, &path);
    let buf = editor.active_document_id().get();

    let errors = editor.load_plugins_from(
        &[plugins.path().to_path_buf()],
        &plugins.path().join("missing_init.lua"),
    );

    assert!(errors.is_empty(), "{errors:?}");
    lua_ok(
        &editor,
        &format!("assert(_G.loaded == '{buf}:opened', tostring(_G.loaded))"),
    );
}

fn buffer_text(editor: &Editor<MockTerminal>, id: u64) -> String {
    editor
        .document_manager
        .get_document(DocumentId::new(id))
        .unwrap()
        .buffer()
        .to_string()
}

#[test]
fn edit_queued_after_show_lands_in_the_shown_buffer() {
    let (mut editor, first, second) = editor_with_two_buffers();
    lua_ok(
        &editor,
        &format!(
            "local b = rift.buf({first})
             b:show()
             b:insert({{ row = 1, col = 0 }}, 'x')"
        ),
    );
    editor.apply_plugin_mutations();
    assert_eq!(editor.active_document_id().get(), first);
    assert_eq!(buffer_text(&editor, first), "xfirst");
    assert_eq!(buffer_text(&editor, second), "second");
}

#[test]
fn edit_queued_before_show_lands_in_the_buffer_current_when_queued() {
    let (mut editor, first, second) = editor_with_two_buffers();
    lua_ok(
        &editor,
        &format!(
            "rift.buf():insert({{ row = 1, col = 0 }}, 'x')
             rift.buf({first}):show()"
        ),
    );
    editor.apply_plugin_mutations();
    assert_eq!(editor.active_document_id().get(), first);
    assert_eq!(buffer_text(&editor, first), "first");
    assert_eq!(buffer_text(&editor, second), "xsecond");
}

#[test]
fn switching_to_an_unknown_buffer_raises_without_changing_the_current_buffer() {
    let (mut editor, _, second) = editor_with_two_buffers();
    lua_ok(
        &editor,
        &format!(
            "local w = rift.win()
             local ok, err = pcall(w.set_buf, w, 9999)
             assert(not ok and tostring(err):find('no open buffer 9999'), tostring(err))
             assert(w:buf().id == {second})"
        ),
    );
    editor.apply_plugin_mutations();
    assert_eq!(editor.active_document_id().get(), second);
}

#[test]
fn text_edits_read_back_in_the_same_call_and_match_the_editor() {
    let mut editor = lua_editor("one\ntwo\nthree\n");
    lua_ok(
        &editor,
        r"
        local b = rift.buf()
        b:insert({ row = 2, col = 0 }, '>')
        assert(b:line(2) == '>two')
        b:delete({ start = { row = 2, col = 0 }, stop = { row = 2, col = 2 } })
        assert(b:line(2) == 'wo')
        b:set_lines(2, 2, { 'TWO' })
        assert(b:line(2) == 'TWO')
        b:append({ 'four' })
        assert(b:line(4) == 'four')
        b:set_lines(2, 2, {})
        assert(b:line(2) == 'three' and #b:find('TWO') == 0)
        _G.local_text = b:text()
        ",
    );
    sync_applied_writes(&mut editor);
    assert_eq!(
        editor.active_document().buffer().to_string(),
        "one\nthree\nfour\n"
    );
    lua_ok(
        &editor,
        "assert(rift.buf():text() == _G.local_text, _G.local_text)",
    );
}

#[test]
fn clipboard_edits_read_back_only_changes_the_document_accepts() {
    use crate::document::{manager::Placement, Document};
    use crate::wrap::RangeKind;

    let mut editor = lua_editor("one\n");
    editor.clipboard_ring.push_str("old", RangeKind::Charwise);
    editor.clipboard_ring.push_str("new", RangeKind::Charwise);
    let id = editor.document_manager.next_id();
    let mut clipboard = Document::new_clipboard(id).unwrap();
    clipboard.populate_clipboard_buffer(editor.clipboard_ring.entries());
    editor.open_buffer(clipboard, Placement::Background);
    editor.focus_document(id).unwrap();
    editor.update_lua_state();
    lua_ok(
        &editor,
        "local b = rift.buf()
         local before = b:line(1)
         local pos = { row = 1, col = 1 }
         b:insert(pos, 'x')
         assert(b:line(1) == before)
         b:insert(pos, '9')
         _G.edited = before:sub(1, 1) .. '9' .. before:sub(2)
         assert(b:line(1) == _G.edited)",
    );
    sync_applied_writes(&mut editor);
    lua_ok(&editor, "assert(rift.buf():line(1) == _G.edited)");
}

#[test]
fn unapplied_text_edit_is_replaced_on_next_sync() {
    let mut editor = lua_editor("one\n");
    lua_ok(
        &editor,
        "local b = rift.buf() b:insert({ row = 1, col = 0 }, 'x')
         assert(b:line(1) == 'xone')",
    );
    drop_queued_writes(&mut editor);
    lua_ok(&editor, "assert(rift.buf():text() == 'one\\n')");
}

#[test]
fn cursor_moves_read_back_in_the_same_call() {
    let mut editor = lua_editor("one\ntwo\nthree\n");
    lua_ok(
        &editor,
        "local w = rift.win()
         assert(not pcall(w.set_cursor, w, { row = 2, col = 50 }))
         w:set_cursor({ row = 2, col = 3 })
         local p = w:cursor()
         assert(p.row == 2 and p.col == 3)
         w:set_cursor({ row = 3, col = 0 })
         p = w:cursor()
         assert(p.row == 3 and p.col == 0)",
    );
    sync_applied_writes(&mut editor);
    lua_ok(
        &editor,
        "local p = rift.win():cursor() assert(p.row == 3 and p.col == 0)",
    );
}

#[test]
fn unapplied_cursor_move_is_replaced_on_next_sync() {
    let mut editor = lua_editor("one\ntwo\n");
    lua_ok(
        &editor,
        "local w = rift.win() w:set_cursor({ row = 2, col = 1 })
         local p = w:cursor() assert(p.row == 2 and p.col == 1)",
    );
    drop_queued_writes(&mut editor);
    lua_ok(
        &editor,
        "local p = rift.win():cursor() assert(p.row == 1 and p.col == 0)",
    );
}

#[test]
fn scroll_and_line_ending_read_back_in_the_same_call() {
    let mut editor = lua_editor(&"one\n".repeat(100));
    lua_ok(
        &editor,
        "local w = rift.win()
         w:set_scroll(6, 2)
         w:buf():set_opt('line_ending', 'crlf')
         local top, left = w:scroll()
         assert(top == 6 and left == 2)
         assert(w:buf():opt('line_ending') == 'crlf')",
    );
    sync_applied_writes(&mut editor);
    lua_ok(
        &editor,
        "local top, left = rift.win():scroll()
         assert(top == 6 and left == 2 and rift.buf():info().line_ending == 'crlf')",
    );
}

#[test]
fn plugin_scroll_follows_the_focused_split_and_survives_closing_its_neighbor() {
    let mut editor = lua_editor(&"one\n".repeat(100));
    let left = editor.split_tree.focused_window_id();
    let right = editor
        .split_window(
            crate::split::tree::SplitDirection::Vertical,
            editor.active_document_id(),
        )
        .unwrap();
    editor.update_lua_state();
    lua_ok(&editor, "rift.win():set_scroll(6, 2)");
    sync_applied_writes(&mut editor);
    editor.focus_window(left);
    editor.update_lua_state();
    lua_ok(
        &editor,
        "local top, left = rift.win():scroll() assert(top == 1 and left == 0)",
    );

    editor.focus_window(right);
    assert!(editor.close_window(left));
    editor.update_lua_state();
    lua_ok(
        &editor,
        "local top, left = rift.win():scroll() assert(top == 6 and left == 2)",
    );
}

#[test]
fn unapplied_scroll_and_line_ending_are_replaced_on_next_sync() {
    let mut editor = lua_editor(&"one\n".repeat(100));
    lua_ok(
        &editor,
        "local w = rift.win()
         w:set_scroll(6, 2)
         w:buf():set_opt('line_ending', 'crlf')
         assert(w:scroll() == 6 and w:buf():opt('line_ending') == 'crlf')",
    );
    drop_queued_writes(&mut editor);
    lua_ok(
        &editor,
        "local top, left = rift.win():scroll()
         assert(top == 1 and left == 0 and rift.buf():opt('line_ending') == 'lf')",
    );
}

#[test]
fn annotation_edits_read_back_in_the_same_call() {
    let mut editor = lua_editor("hello\n");
    lua_ok(
        &editor,
        "local b = rift.buf()
         local pos = { row = 1, col = 1 }
         local kept = b:annotate({ kind = 'keep.mark', pos = pos, actions = { { verb = 'go' } } })
         local a = b:annotations({ id = kept })[1]
         assert(a.kind == 'keep.mark' and a.interactive and a.pos.row == 1 and a.pos.col == 1)
         assert(#b:annotations({ pos = pos }) == 1)
         b:update_annotation(kept, { visible = false })
         assert(b:annotations({ id = kept })[1].visible == false)
         local gone = b:annotate({ kind = 'probe.a', row = 1 })
         b:unannotate({ id = gone })
         assert(#b:annotations({ id = gone }) == 0)
         b:annotate({ kind = 'probe.b', row = 1 })
         b:unannotate({ kind = 'probe.' })
         assert(#b:annotations({ kind = 'probe.' }) == 0)
         _G.kept = kept",
    );
    sync_applied_writes(&mut editor);
    lua_ok(
        &editor,
        "local b = rift.buf()
         assert(b:annotations({ id = _G.kept })[1].visible == false)
         assert(#b:annotations({ kind = 'probe.' }) == 0)",
    );
}

#[test]
fn unapplied_annotation_add_is_replaced_on_next_sync() {
    let mut editor = lua_editor("hello\n");
    lua_ok(
        &editor,
        "local b = rift.buf()
         _G.id = b:annotate({ kind = 'probe.mark', row = 1 })
         assert(#b:annotations({ id = _G.id }) == 1)",
    );
    drop_queued_writes(&mut editor);
    lua_ok(
        &editor,
        "assert(#rift.buf():annotations({ id = _G.id }) == 0)",
    );
}

#[test]
fn timer_callback_reads_the_cursor_moved_after_it_was_scheduled() {
    let mut editor = lua_editor("one\ntwo\n");
    lua_ok(
        &editor,
        "rift.timer.start(0, function() _G.seen = rift.win():cursor() end)",
    );
    editor
        .active_document()
        .set_cursor(4, CursorCause::User)
        .unwrap();
    editor.tick().unwrap();
    lua_ok(&editor, "assert(_G.seen.row == 2 and _G.seen.col == 0)");
}

#[test]
fn setting_cursor_hold_delay_moves_the_hold_deadline() {
    let mut editor = lua_editor("one\ntwo\n");
    let default = editor.plugin_host.next_timer_deadline().unwrap();
    editor.execute_command_line("set plugins.cursor_hold_delay 150");
    let cli = editor.plugin_host.next_timer_deadline().unwrap();
    assert_eq!(
        default.duration_since(cli),
        std::time::Duration::from_millis(250)
    );
    lua_ok(
        &editor,
        "rift.opt.set('plugins.cursor_hold_delay', 50)
         rift.event.on('CursorHold', function() _G.held = true end)",
    );
    editor.apply_plugin_mutations();
    let shortened = editor.plugin_host.next_timer_deadline().unwrap();
    assert_eq!(
        cli.duration_since(shortened),
        std::time::Duration::from_millis(100)
    );
    lua_ok(
        &editor,
        "rift.timer.start(0, function() _G.timer_saw_hold = _G.held end)",
    );
    assert!(editor.fire_due_plugin_timers(shortened.max(crate::time::Instant::now())));
    lua_ok(&editor, "assert(_G.held and _G.timer_saw_hold)");
}

#[test]
fn switching_between_unchanged_buffers_resends_neither() {
    let (mut editor, first, second) = editor_with_two_buffers();
    for (id, text) in [(first, "first"), (second, "second"), (first, "first")] {
        editor.focus_document(DocumentId::new(id)).unwrap();
        assert!(editor
            .lua_buf_snapshots()
            .into_iter()
            .flatten()
            .all(|(_, update)| update.text.is_none()));
        editor.update_lua_state();
        lua_ok(
            &editor,
            &format!("local b = rift.buf() assert(b.id == {id} and b:text() == '{text}')"),
        );
    }
}

#[test]
fn closed_buffer_drops_out_of_the_snapshot() {
    let (mut editor, first, second) = editor_with_two_buffers();
    lua_ok(
        &editor,
        "_G.closed = rift.buf() _G.closed:close({ force = true })",
    );
    sync_applied_writes(&mut editor);
    assert!(editor
        .document_manager
        .get_document(DocumentId::new(second))
        .is_none());
    lua_ok(
        &editor,
        &format!(
            "local list = rift.buf.list()
             assert(#list == 1 and list[1].id == {first} and not _G.closed:is_valid())"
        ),
    );
}

#[test]
fn writing_to_a_buffer_closed_in_the_same_batch_logs_without_a_toast() {
    use crate::notification::{MessageEntry, NotificationType};

    let (mut editor, first, second) = editor_with_two_buffers();
    lua_ok(
        &editor,
        "local b = rift.buf()
         rift.cmd.run('bdelete!')
         b:set_var('probe', 'discarded')",
    );
    editor.apply_plugin_mutations();
    assert!(editor
        .document_manager
        .get_document(DocumentId::new(second))
        .is_none());
    assert!(editor
        .document_manager
        .get_document(DocumentId::new(first))
        .unwrap()
        .vars()
        .get("probe")
        .is_none());
    let expected = format!("plugin set_buffer_var skipped: buffer {second} is closed");
    assert!(editor.state.notifications.message_log().iter().any(|entry| {
        matches!(entry, MessageEntry::Notification { kind: NotificationType::Info, message, .. } if message == &expected)
    }));
    assert_eq!(notification_count(&editor, &expected), 0);
}

#[test]
fn scratch_open_and_close_expose_the_buffer_being_left() {
    let mut editor = lua_editor("first\n");
    let first = editor.active_document_id().get();
    lua_ok(
        &editor,
        "rift.event.on('BufLeave', function(ev) _G.left = { ev.buf, rift.buf() } end)
         rift.event.on('BufEnter', function(ev) _G.entered = { ev.buf, rift.buf() } end)
         rift.buf.create({ scratch = true, lines = { 'second' } })",
    );
    editor.apply_plugin_mutations();
    let second = editor.active_document_id().get();
    assert_ne!(first, second);
    lua_ok(
        &editor,
        &format!(
            "assert(_G.left[1].id == {first} and _G.left[2] == _G.left[1])
             assert(_G.entered[1].id == {second} and _G.entered[2] == _G.entered[1])
             rift.buf():close({{ force = true }})"
        ),
    );
    editor.apply_plugin_mutations();
    lua_ok(
        &editor,
        &format!(
            "assert(_G.left[1].id == {second} and _G.left[2] == _G.left[1])
             assert(_G.entered[1].id == {first} and _G.entered[2] == _G.entered[1])"
        ),
    );
}

#[test]
fn win_leave_and_win_enter_read_the_focus_change() {
    let mut editor = lua_editor("hello\n");
    let first = editor.split_tree.focused_window_id();
    do_vsplit(&mut editor);
    let second = editor.split_tree.focused_window_id();
    assert_ne!(first, second);
    lua_ok(
        &editor,
        "rift.event.on('WinLeave', function(ev)
           if ev.win == rift.win() then _G.leave = ev.win end
         end)
         rift.event.on('WinEnter', function(ev)
           if ev.win == rift.win() then _G.enter, _G.previous = ev.win, rift.win.previous() end
         end)",
    );
    editor.focus_window(first);
    let (first, second) = (first.get(), second.get());
    lua_ok(
        &editor,
        &format!("assert(_G.leave.id == {second} and _G.enter.id == {first} and _G.previous.id == {second})"),
    );
}

fn split_editor_recording_layout_on(event: &str) -> Editor<MockTerminal> {
    let mut editor = lua_editor("first\n");
    do_vsplit(&mut editor);
    lua_ok(
        &editor,
        "rift.buf.create({ scratch = true, lines = { 'second' } })",
    );
    sync_applied_writes(&mut editor);
    lua_ok(
        &editor,
        &format!(
            "local function layout()
               local t = {{}}
               for _, w in ipairs(rift.win.list()) do
                 local p = w:info()
                 t[#t + 1] = w.id .. ':' .. w:buf().id .. ':' .. p.row .. ':' .. p.col
               end
               table.sort(t)
               return table.concat(t, ' ')
             end
             _G.layout = layout
             _G.before, _G.before_focus, _G.before_previous = layout(), rift.win(), rift.win.previous()
             _G.focus_col, _G.previous_col = _G.before_focus:info().col, _G.before_previous:info().col
             _G.focus_buf, _G.previous_buf = _G.before_focus:buf(), _G.before_previous:buf()
             rift.event.on('{event}', function(ev)
               _G.seen, _G.seen_event = layout(), ev
               _G.seen_focus, _G.seen_previous = rift.win(), rift.win.previous()
             end)"
        ),
    );
    editor
}

fn assert_handler_saw_the_updated_layout(editor: &Editor<MockTerminal>) {
    editor.update_lua_state();
    lua_ok(
        editor,
        "assert(_G.seen ~= nil and _G.seen ~= _G.before and _G.seen == _G.layout(),
           tostring(_G.before) .. ' -> ' .. tostring(_G.seen) .. ' vs ' .. _G.layout())",
    );
}

fn assert_handler_saw_the_exchanged_panes(editor: &Editor<MockTerminal>) {
    assert_handler_saw_the_updated_layout(editor);
    lua_ok(
        editor,
        "assert(_G.before_focus:info().col == _G.previous_col and _G.before_focus:buf() == _G.focus_buf)
         assert(_G.before_previous:info().col == _G.focus_col and _G.before_previous:buf() == _G.previous_buf)
         assert(_G.seen_event.win1 == _G.before_focus and _G.seen_event.win2 == _G.before_previous)
         assert(_G.seen_focus == _G.before_previous and _G.seen_previous == _G.before_focus)",
    );
}

#[test]
fn win_moved_from_split_command_reads_the_updated_window_list() {
    let mut editor = split_editor_recording_layout_on("WinMoved");
    editor.do_split_window(
        crate::split::tree::SplitDirection::Vertical,
        crate::command_line::commands::types::SplitSubcommand::Move(
            crate::split::navigation::Direction::Left,
        ),
    );
    assert_handler_saw_the_updated_layout(&editor);
}

#[test]
fn win_moved_from_plugin_mutation_reads_the_updated_window_list() {
    let mut editor = split_editor_recording_layout_on("WinMoved");
    lua_ok(&editor, "rift.win():move('left')");
    editor.apply_plugin_mutations();
    assert_handler_saw_the_updated_layout(&editor);
}

#[test]
fn win_swapped_from_split_command_reads_the_updated_window_list() {
    let mut editor = split_editor_recording_layout_on("WinSwapped");
    editor.do_split_window(
        crate::split::tree::SplitDirection::Vertical,
        crate::command_line::commands::types::SplitSubcommand::Exchange,
    );
    assert_handler_saw_the_exchanged_panes(&editor);
}

#[test]
fn win_swapped_from_plugin_mutation_reads_the_updated_window_list() {
    let mut editor = split_editor_recording_layout_on("WinSwapped");
    lua_ok(&editor, "rift.win():exchange()");
    editor.apply_plugin_mutations();
    assert_handler_saw_the_exchanged_panes(&editor);
}

#[test]
fn window_lifecycle_hooks_see_the_completed_layout_change() {
    let mut editor = lua_editor("hello\n");
    lua_ok(
        &editor,
        "rift.event.on('WinNew', function(ev)
           for _, w in ipairs(rift.win.list()) do
             if w == ev.win and w:buf() == ev.buf then _G.opened = ev.win end
           end
         end)
         rift.event.on('WinClosed', function(ev)
           for _, w in ipairs(rift.win.list()) do assert(w ~= ev.win) end
           assert(not ev.win:is_valid())
           _G.closed = ev.win
         end)",
    );
    do_vsplit(&mut editor);
    let id = editor.split_tree.focused_window_id();
    assert!(editor.close_window(id));
    lua_ok(
        &editor,
        &format!(
            "assert(_G.opened == _G.closed and _G.closed.id == {})",
            id.get()
        ),
    );
}

#[test]
fn window_list_tracks_splits() {
    let mut editor = lua_editor("hello\n");
    lua_ok(
        &editor,
        "local wins = rift.win.list()
         assert(#wins == 1)
         _G.original, _G.width = wins[1], wins[1]:info().width",
    );
    do_vsplit(&mut editor);
    editor.update_lua_state();
    lua_ok(
        &editor,
        "local wins = rift.win.list()
         assert(#wins == 2 and wins[1] ~= wins[2])
         assert((wins[1] == _G.original or wins[2] == _G.original) and _G.original:info().width < _G.width)",
    );
}

#[test]
fn window_handles_are_interned_and_track_the_focused_window() {
    let mut editor = lua_editor("one\n");
    lua_ok(
        &editor,
        "local w = rift.win()
         _G.original, _G.by_window = w, { [w] = 'original' }
         assert(w == rift.win(w.id) and w:buf() == rift.buf())
         assert(not pcall(function() return rift.win(999) end))",
    );
    do_vsplit(&mut editor);
    editor.update_lua_state();
    lua_ok(
        &editor,
        "local w = rift.win()
         assert(w ~= _G.original and w:info().current and not _G.original:info().current)
         assert(_G.by_window[rift.win(_G.original.id)] == 'original')",
    );
}

#[test]
fn window_cursor_reads_and_writes_byte_positions() {
    let mut editor = lua_editor("é two\n界z\n");
    editor
        .active_document()
        .set_cursor(2, CursorCause::User)
        .unwrap();
    editor.update_lua_state();
    lua_ok(
        &editor,
        "local w = rift.win()
         local p = w:cursor()
         assert(p.row == 1 and p.col == 3)
         w:set_cursor({ row = 2, col = 3 })
         p = w:cursor()
         assert(p.row == 2 and p.col == 3)",
    );
    sync_applied_writes(&mut editor);
    lua_ok(
        &editor,
        "local p = rift.win():cursor() assert(p.row == 2 and p.col == 3)",
    );
}

#[cfg(feature = "lsp")]
fn lsp_diagnostic(col: u32, message: &str) -> crate::lsp::protocol::LspDiagnostic {
    use crate::lsp::protocol::{LspDiagnostic, LspPosition, LspRange};

    LspDiagnostic {
        range: LspRange {
            start: LspPosition {
                line: 0,
                character: col,
            },
            end: LspPosition {
                line: 0,
                character: col + 1,
            },
        },
        severity: Some(1),
        message: message.to_string(),
        source: None,
    }
}

#[cfg(feature = "lsp")]
#[test]
fn lsp_diagnostics_changes_reach_plugin() {
    use crate::lsp::protocol::{normalize_uri, path_to_uri};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Sync Probe.txt");
    std::fs::write(&path, "hello\n").unwrap();
    let mut editor = lua_editor("");
    open_and_load(&mut editor, &path);
    let uri = normalize_uri(&path_to_uri(&path));
    for message in ["first", "second"] {
        editor
            .lsp_diagnostics
            .insert(uri.clone(), vec![lsp_diagnostic(1, message)]);
        editor.update_lua_state();
        lua_ok(
            &editor,
            &format!("local d = rift.diagnostic.get({{ ns = 'lsp' }}) assert(#d == 1 and d[1].message == '{message}')"),
        );
    }
}

#[cfg(feature = "lsp")]
#[test]
fn lsp_diagnostic_columns_are_byte_offsets_on_the_open_buffer() {
    use crate::lsp::protocol::{normalize_uri, path_to_uri};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("probe.txt");
    std::fs::write(&path, "héllo\n").unwrap();
    let mut editor = lua_editor("");
    open_and_load(&mut editor, &path);
    let uri = normalize_uri(&path_to_uri(&path));
    editor
        .lsp_diagnostics
        .insert(uri, vec![lsp_diagnostic(2, "probe")]);
    editor.update_lua_state();
    lua_ok(
        &editor,
        "local p = rift.diagnostic.get({ ns = 'lsp' })[1].range.start
         assert(p.row == 1 and p.col == 3, p.col)",
    );
}

fn lua_text_literal(text: &str) -> String {
    format!("[==[\n{text}]==]")
}

#[test]
fn lua_reads_match_the_document_across_interleaved_editor_and_plugin_edits() {
    let mut editor = lua_editor("alpha\nbeta\ngamma\n");
    editor.call_plugins(|editor| {
        lua_ok(
            editor,
            "_G.seen = nil
             rift.event.on('TextChanged', function(ev) _G.seen = ev.buf:text() end)",
        );
    });
    let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = |bound: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        usize::try_from(seed % bound as u64).unwrap()
    };
    for _ in 0..300 {
        let len = editor.active_document().buffer().len();
        match next(4) {
            0 => {
                let at = next(len + 1);
                let text = ["z", "\n", "é", "xy\nw"][next(4)];
                editor
                    .active_document()
                    .edit(Edit::insert(at, text), EditSource::User)
                    .unwrap();
            }
            1 if len > 0 => {
                let start = next(len);
                let end = (start + 1 + next(3)).min(len);
                editor
                    .active_document()
                    .edit(Edit::delete(start..end), EditSource::User)
                    .unwrap();
            }
            2 => {
                editor.call_plugins(|editor| {
                    lua_ok(
                        editor,
                        "local b = rift.buf()
                         b:insert({ row = 1, col = 0 }, 'p')
                         _G.after_write = b:text()",
                    );
                });
                let expected = lua_text_literal(&editor.active_document().buffer().to_string());
                editor.call_plugins(|editor| {
                    lua_ok(editor, &format!("assert(_G.after_write == {expected})"));
                });
            }
            _ => {
                let buffer = editor.active_document().buffer();
                let start = buffer
                    .line_index
                    .get_line_start(next(buffer.get_total_lines()));
                editor
                    .active_document()
                    .set_cursor(start, CursorCause::User)
                    .unwrap();
            }
        }
        editor.deliver_frame_events();
        let expected = lua_text_literal(&editor.active_document().buffer().to_string());
        editor.call_plugins(|editor| {
            lua_ok(
                editor,
                &format!(
                    "assert(rift.buf():text() == {expected}, rift.buf():text())
                     assert(_G.seen == nil or _G.seen == {expected}, _G.seen)
                     _G.seen = nil"
                ),
            );
        });
    }
}
