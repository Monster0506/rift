use super::common::*;
use super::*;
use crate::test_utils::MockTerminal;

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
fn set_selection_rejects_positions_outside_the_buffer_and_block_text() {
    let editor = lua_editor("one two\n");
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
         local ok, err = pcall(function() return b:selection_text() end) \
         assert(not ok and tostring(err):find('not supported yet'), tostring(err))",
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
fn mode_set_rejects_unenterable_unknown_names_and_callbacks() {
    let editor = lua_editor("one\n");
    lua_ok(
        &editor,
        "local ok, err = pcall(rift.mode.set, 'operator_pending') \
         assert(not ok and tostring(err):find('operator_pending'), tostring(err)) \
         ok, err = pcall(rift.mode.set, 'rename') \
         assert(not ok and tostring(err):find('rename cannot be entered'), tostring(err)) \
         ok, err = pcall(rift.mode.set, 'bogus') \
         assert(not ok and tostring(err):find('unknown mode'), tostring(err)) \
         ok, err = pcall(rift.mode.set, 'normal', function() end) \
         assert(not ok and tostring(err):find('not supported yet'), tostring(err))",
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
    editor.set_window_scroll(focused, 5, 0, 5);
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
         assert(not ok and tostring(err):find('not supported yet'), tostring(err)) \
         ok, err = pcall(w.close, w, { force = true }) \
         assert(not ok and tostring(err):find('not supported yet'), tostring(err)) \
         ok, err = pcall(w.close, w, nil, function() end) \
         assert(not ok and tostring(err):find('not supported yet'), tostring(err))",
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
         local ok, err = pcall(w.resize, w, { width = 10 }, function() end) \
         assert(not ok and tostring(err):find('not supported yet'), tostring(err))",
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
        "rift.win():set_opt('wrap', 0) assert(rift.win():opt('wrap') == 0)",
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
fn buffer_history_methods_reject_bad_arguments_and_unbuilt_features() {
    let editor = lua_editor("one\n");
    lua_ok(
        &editor,
        "local b = rift.buf() \
         for _, bad in ipairs({ 0, -1 }) do \
           local ok, err = pcall(b.undo, b, bad) \
           assert(not ok and tostring(err):find('count out of range'), tostring(err)) \
         end \
         local ok, err = pcall(b.undo, b, 1, function() end) \
         assert(not ok and tostring(err):find('not supported yet'), tostring(err)) \
         ok, err = pcall(b.undo_goto, b, -3) \
         assert(not ok and tostring(err):find('sequence out of range'), tostring(err)) \
         ok, err = pcall(b.undo_join, b) \
         assert(not ok and tostring(err):find('not supported yet'), tostring(err)) \
         ok, err = pcall(b.undo_tree, b, function() end) \
         assert(not ok and tostring(err):find('not supported yet'), tostring(err))",
    );
}
