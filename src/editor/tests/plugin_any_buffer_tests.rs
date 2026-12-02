use super::common::*;
use super::*;
use crate::document::DocumentId;
use crate::test_utils::MockTerminal;

fn lua_ok(editor: &Editor<MockTerminal>, code: &str) {
    let err = editor.plugin_host.lua_exec(code);
    assert!(err.is_none(), "{err:?}");
}

fn doc(editor: &Editor<MockTerminal>, id: u64) -> &crate::document::Document {
    editor
        .document_manager
        .get_document(DocumentId::new(id))
        .unwrap()
}

fn text(editor: &Editor<MockTerminal>, id: u64) -> String {
    doc(editor, id).buffer().to_string()
}

fn sync(editor: &mut Editor<MockTerminal>) {
    editor.apply_plugin_mutations();
    editor.update_lua_state();
}

fn background_file() -> (tempfile::TempDir, Editor<MockTerminal>, u64, u64) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("first.txt");
    std::fs::write(&path, "alpha\nbeta").unwrap();
    let mut editor = create_editor();
    open_and_load(&mut editor, &path);
    editor.plugin_host.mark_lua_used();
    editor.update_lua_state();
    let first = editor.active_document_id().get();
    lua_ok(
        &editor,
        "rift.buf.create({ scratch = true, name = 'second', lines = { 'second' } })",
    );
    sync(&mut editor);
    let second = editor.active_document_id().get();
    assert_ne!(first, second);
    (dir, editor, first, second)
}

#[test]
fn buffer_handle_lookup_lines_and_info_raise_on_bad_input() {
    let (_dir, editor, first, _second) = background_file();
    lua_ok(
        &editor,
        &format!(
            "local b = rift.buf({first})
             assert(b.id == {first})
             local lines = b:lines()
             assert(#lines == 2 and lines[1] == 'alpha' and lines[2] == 'beta')
             assert(b:lines(2, 2)[1] == 'beta')
             assert(not pcall(function() return b:lines(1, 5) end))
             assert(b:info().line_count == 2)
             assert(not pcall(function() return rift.buf(9999) end))"
        ),
    );
}

#[test]
fn set_text_replaces_a_char_range_and_returns_the_end_position() {
    let (_dir, mut editor, first, _) = background_file();
    lua_ok(
        &editor,
        &format!(
            "local b = rift.buf({first})
             local e = b:set_text({{ start = {{ row = 1, col = 0 }}, stop = {{ row = 1, col = 5 }} }}, 'ALPHA!')
             assert(e.row == 1 and e.col == 6)
             assert(b:text() == 'ALPHA!\\nbeta')"
        ),
    );
    sync(&mut editor);
    assert_eq!(text(&editor, first), "ALPHA!\nbeta");
}

#[test]
fn apply_edits_returns_ends_in_input_order_and_undoes_as_one_step() {
    let (_dir, mut editor, first, _) = background_file();
    lua_ok(
        &editor,
        &format!(
            "local b = rift.buf({first})
             local ends = b:apply_edits({{
                 {{ range = {{ start = {{ row = 2, col = 0 }}, stop = {{ row = 2, col = 4 }} }}, text = 'B' }},
                 {{ range = {{ start = {{ row = 1, col = 0 }}, stop = {{ row = 1, col = 5 }} }}, text = 'A' }},
             }})
             assert(ends[1].row == 2 and ends[1].col == 1)
             assert(ends[2].row == 1 and ends[2].col == 1)
             assert(b:text() == 'A\\nB')"
        ),
    );
    sync(&mut editor);
    assert_eq!(text(&editor, first), "A\nB");

    editor.focus_document(DocumentId::new(first)).unwrap();
    editor.execute_command_line("undo");
    assert_eq!(text(&editor, first), "alpha\nbeta");
}

#[test]
fn apply_edits_maps_ends_on_the_same_row() {
    let (_dir, editor, first, _) = background_file();
    lua_ok(
        &editor,
        &format!(
            "local b = rift.buf({first})
             local ends = b:apply_edits({{
                 {{ range = {{ start = {{ row = 1, col = 3 }}, stop = {{ row = 1, col = 5 }} }}, text = 'XYZ' }},
                 {{ range = {{ start = {{ row = 1, col = 0 }}, stop = {{ row = 1, col = 2 }} }}, text = 'q' }},
             }})
             assert(ends[1].col == 5)
             assert(ends[2].col == 1)
             assert(b:text() == 'qpXYZ\\nbeta')"
        ),
    );
}

#[test]
fn overlapping_edits_raise_and_queue_nothing() {
    let (_dir, mut editor, first, _) = background_file();
    lua_ok(
        &editor,
        &format!(
            "local b = rift.buf({first})
             local ok, err = pcall(function() return b:apply_edits({{
                 {{ range = {{ start = {{ row = 1, col = 0 }}, stop = {{ row = 1, col = 3 }} }}, text = 'x' }},
                 {{ range = {{ start = {{ row = 1, col = 2 }}, stop = {{ row = 1, col = 4 }} }}, text = 'y' }},
             }}) end)
             assert(not ok and tostring(err):find('overlap'))
             assert(b:text() == 'alpha\\nbeta')"
        ),
    );
    sync(&mut editor);
    assert_eq!(text(&editor, first), "alpha\nbeta");
}

#[test]
fn text_ranges_and_bad_positions_follow_the_contract() {
    let (_dir, editor, first, _) = background_file();
    lua_ok(
        &editor,
        &format!(
            "local b = rift.buf({first})
             assert(b:text({{ start = {{ row = 1, col = 1 }}, stop = {{ row = 2, col = 2 }} }}) == 'lpha\\nbe')
             assert(b:text({{ start = {{ row = 1, col = 0 }}, stop = {{ row = 2, col = 0 }}, kind = 'line' }}) == 'alpha\\n')
             assert(b:text({{ start = {{ row = 2, col = 0 }}, stop = {{ row = 3, col = 0 }}, kind = 'line' }}) == 'beta')
             local ok, err = pcall(function() return b:text({{ start = {{ row = 1, col = 0 }}, stop = {{ row = 1, col = 1 }}, kind = 'block' }}) end)
             assert(not ok and tostring(err):find('block'))
             local ok2, err2 = pcall(function() return b:set_text({{ start = {{ row = 1, col = 99 }}, stop = {{ row = 1, col = 99 }} }}, 'x') end)
             assert(not ok2 and tostring(err2):find('position out of range'))
             assert(b:text() == 'alpha\\nbeta')"
        ),
    );
}

#[test]
fn offset_and_pos_use_byte_offsets_and_row_col() {
    let (_dir, editor, _first, _second) = background_file();
    lua_ok(
        &editor,
        r"
        local b = rift.buf.create { lines = { 'héllo', 'beta' } }
        assert(b:offset({ row = 1, col = 3 }) == 3)
        assert(b:offset({ row = 2, col = 4 }) == 11)
        local p = b:pos(8)
        assert(p.row == 2 and p.col == 1)
        local ok, err = pcall(function() return b:pos(2) end)
        assert(not ok and tostring(err):find('position out of range'), tostring(err))
        ",
    );
}

#[test]
fn closing_the_active_buffer_keeps_the_editor_running() {
    let (_dir, mut editor, _first, second) = background_file();
    lua_ok(&editor, &format!("rift.buf({second}):close()"));
    sync(&mut editor);
    assert!(!editor.should_quit());
    assert!(editor
        .document_manager
        .get_document(DocumentId::new(second))
        .is_none());
}

#[test]
fn closed_handle_reads_invalid_at_once_and_raises_on_use() {
    let (_dir, mut editor, first, _second) = background_file();
    lua_ok(
        &editor,
        &format!(
            "local h = rift.buf({first})
             h:close()
             assert(not h:is_valid())
             local ok, err = pcall(function() return h:lines() end)
             assert(not ok and tostring(err):find('is closed'), tostring(err))"
        ),
    );
    sync(&mut editor);
    assert!(editor
        .document_manager
        .get_document(DocumentId::new(first))
        .is_none());
}

#[test]
fn unsaved_buffer_stays_open_without_force() {
    let (_dir, mut editor, first, _second) = background_file();
    lua_ok(
        &editor,
        &format!(
            "local h = rift.buf({first})
             h:set_text({{ start = {{ row = 1, col = 0 }}, stop = {{ row = 1, col = 0 }} }}, 'x')
             h:close()"
        ),
    );
    sync(&mut editor);
    assert_eq!(text(&editor, first), "xalpha\nbeta");
}

#[test]
fn closing_the_last_buffer_leaves_an_empty_scratch() {
    let mut editor = create_editor();
    editor.plugin_host.mark_lua_used();
    editor.update_lua_state();
    let only = editor.active_document_id().get();
    lua_ok(&editor, "rift.buf():close()");
    sync(&mut editor);
    assert!(editor
        .document_manager
        .get_document(DocumentId::new(only))
        .is_none());
    assert_eq!(editor.active_document().buffer().to_string(), "");
    assert!(!editor.should_quit());
}

#[test]
fn buf_create_table_form_returns_a_usable_handle() {
    let (_dir, mut editor, _first, _second) = background_file();
    lua_ok(
        &editor,
        r"
        local b = rift.buf.create { lines = { 'one', 'two' } }
        assert(b:lines()[2] == 'two')
        _G.made = b.id
        local ok, err = pcall(rift.buf.create, { scratch = true, kind = 'log' })
        assert(not ok and tostring(err):find('scratch buffers have kind'), tostring(err))
        ",
    );
    sync(&mut editor);
    lua_ok(&editor, "assert(rift.buf(_G.made):lines()[1] == 'one')");
}

#[test]
fn buf_open_returns_the_existing_handle_for_an_open_file() {
    let (_dir, editor, first, _second) = background_file();
    let path = doc(&editor, first).path().unwrap().display().to_string();
    lua_ok(
        &editor,
        &format!("assert(rift.buf.open([[{path}]]).id == {first}, 'expected the open handle')"),
    );
}

#[test]
fn buf_open_loads_a_new_path_in_the_background() {
    let (dir, mut editor, _first, _second) = background_file();
    let path = dir.path().join("third.txt");
    std::fs::write(&path, "gamma").unwrap();
    let active = editor.active_document_id().get();
    lua_ok(
        &editor,
        &format!(
            "_G.h = rift.buf.open([[{}]]); assert(_G.h:is_valid())",
            path.display()
        ),
    );
    sync(&mut editor);
    let opened = editor
        .document_manager
        .find_open_document_id(&path)
        .expect("opened file is registered")
        .get();
    assert_eq!(
        editor.active_document_id().get(),
        active,
        "open must not steal focus"
    );
    lua_ok(&editor, &format!("assert(_G.h.id == {opened})"));
}

#[test]
fn buf_open_of_a_directory_reports_creation_failed() {
    let (dir, mut editor, _first, _second) = background_file();
    lua_ok(
        &editor,
        &format!("_G.h = rift.buf.open([[{}]])", dir.path().display()),
    );
    sync(&mut editor);
    lua_ok(&editor, "assert(not _G.h:is_valid())");
    let err = editor
        .plugin_host
        .lua_exec("return _G.h:info()")
        .expect("reading a failed handle raises");
    assert!(format!("{err:?}").contains("creation failed"), "{err:?}");
}

#[test]
fn buf_open_with_win_shows_an_already_open_buffer_in_that_window() {
    let (dir, mut editor, first, second) = background_file();
    let path = dir.path().join("first.txt");
    lua_ok(
        &editor,
        &format!(
            "rift.buf.open([[{}]], {{ win = rift.win() }})",
            path.display()
        ),
    );
    sync(&mut editor);
    assert_eq!(editor.active_document_id().get(), first);
    assert_ne!(first, second);
    lua_ok(&editor, &format!("assert(rift.win():buf().id == {first})"));
}

#[test]
fn buf_open_with_win_shows_a_newly_opened_file_in_that_window() {
    let (dir, mut editor, _first, _second) = background_file();
    let path = dir.path().join("third.txt");
    std::fs::write(&path, "gamma").unwrap();
    lua_ok(
        &editor,
        &format!(
            "_G.h = rift.buf.open([[{}]], {{ win = rift.win() }})",
            path.display()
        ),
    );
    sync(&mut editor);
    lua_ok(&editor, "assert(rift.win():buf() == _G.h)");
}

#[test]
fn buf_open_rejects_an_unknown_window() {
    let (dir, editor, _first, _second) = background_file();
    let path = dir.path().join("first.txt");
    let err = editor
        .plugin_host
        .lua_exec(&format!(
            "rift.buf.open([[{}]], {{ win = 9999 }})",
            path.display()
        ))
        .expect("an unknown window is rejected");
    assert!(
        format!("{err:?}").contains("no open window 9999"),
        "{err:?}"
    );
}

#[test]
fn buffer_undo_works_on_a_background_buffer() {
    let (_dir, mut editor, first, _second) = background_file();
    lua_ok(
        &editor,
        &format!(
            "rift.buf({first}):set_text({{ start = {{ row = 1, col = 0 }}, stop = {{ row = 1, col = 0 }} }}, 'X')"
        ),
    );
    sync(&mut editor);
    assert_eq!(text(&editor, first), "Xalpha\nbeta");

    lua_ok(&editor, &format!("rift.buf({first}):undo()"));
    sync(&mut editor);

    assert_eq!(text(&editor, first), "alpha\nbeta");
}

fn file_buffer(content: &str) -> (tempfile::TempDir, Editor<MockTerminal>, u64) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sugar.txt");
    std::fs::write(&path, content).unwrap();
    let mut editor = create_editor();
    open_and_load(&mut editor, &path);
    editor.plugin_host.mark_lua_used();
    editor.update_lua_state();
    let id = editor.active_document_id().get();
    (dir, editor, id)
}

#[test]
fn buffer_line_and_set_lines_replace_insert_and_delete_rows() {
    let (_dir, mut editor, id) = file_buffer("alpha\nbeta\ngamma");
    lua_ok(
        &editor,
        &format!(
            "local b = rift.buf({id})
             assert(b:line(2) == 'beta')
             assert(b:line() == 'alpha')
             b:set_lines(2, 2, {{ 'BETA', 'beta2' }})
             assert(b:line(3) == 'beta2')
             b:set_lines(1, 0, {{ 'zero' }})
             assert(b:line(1) == 'zero' and b:line(2) == 'alpha')
             b:set_lines(1, 1, {{}})
             assert(b:line(1) == 'alpha')
             b:set_lines(-1, -1, {{}})
             assert(b:text() == 'alpha\\nBETA\\nbeta2')"
        ),
    );
    sync(&mut editor);
    assert_eq!(text(&editor, id), "alpha\nBETA\nbeta2");
}

#[test]
fn buffer_set_lines_rejects_out_of_range_rows() {
    let (_dir, editor, id) = file_buffer("alpha\nbeta");
    lua_ok(
        &editor,
        &format!(
            "local b = rift.buf({id})
             for _, args in ipairs({{ {{ 0, 1 }}, {{ 1, 9 }}, {{ 4, 3 }}, {{ 3, 2 }} }}) do
               local ok, err = pcall(function() b:set_lines(args[1], args[2], {{ 'x' }}) end)
               assert(not ok and tostring(err):find('out of range'), tostring(err))
             end
             assert(b:text() == 'alpha\\nbeta')"
        ),
    );
}

#[test]
fn buffer_append_keeps_the_final_newline_state() {
    let (_dir, mut editor, id) = file_buffer("alpha\nbeta");
    lua_ok(
        &editor,
        &format!("rift.buf({id}):append({{ 'gamma', 'delta' }})"),
    );
    sync(&mut editor);
    assert_eq!(text(&editor, id), "alpha\nbeta\ngamma\ndelta");

    let (_dir, mut editor, id) = file_buffer("alpha\nbeta\n");
    lua_ok(&editor, &format!("rift.buf({id}):append({{ 'gamma' }})"));
    sync(&mut editor);
    assert_eq!(text(&editor, id), "alpha\nbeta\ngamma\n");
}

#[test]
fn buffer_insert_and_delete_edit_by_position() {
    let (_dir, mut editor, id) = file_buffer("alpha\nbeta");
    lua_ok(
        &editor,
        &format!(
            "local b = rift.buf({id})
             local e = b:insert({{ row = 2, col = 4 }}, '!!')
             assert(e.row == 2 and e.col == 6)
             b:delete({{ start = {{ row = 1, col = 0 }}, stop = {{ row = 1, col = 2 }} }})
             assert(b:text() == 'pha\\nbeta!!')"
        ),
    );
    sync(&mut editor);
    assert_eq!(text(&editor, id), "pha\nbeta!!");
}

#[test]
fn buffer_word_at_returns_the_word_and_its_byte_range() {
    let (_dir, editor, id) = file_buffer("alpha  beta_1\n");
    lua_ok(
        &editor,
        &format!(
            "local b = rift.buf({id})
             local word, range = b:word_at({{ row = 1, col = 9 }})
             assert(word == 'beta_1', tostring(word))
             assert(range.start.col == 7 and range.stop.col == 13 and range.start.row == 1)
             assert(b:word_at() == 'alpha')
             assert(b:word_at({{ row = 1, col = 5 }}) == nil)
             assert(b:word_at({{ row = 1, col = 13 }}) == 'beta_1')
             local ok = pcall(function() return b:word_at({{ row = 1, col = 99 }}) end)
             assert(not ok)
             local ok2 = pcall(function() return b:word_at({{ row = 5, col = 0 }}) end)
             assert(not ok2)"
        ),
    );
}

#[test]
fn buffer_opt_reads_and_writes_one_buffer_only() {
    let (_dir, mut editor, first, second) = background_file();
    lua_ok(
        &editor,
        &format!(
            "local a, b = rift.buf({first}), rift.buf({second})
             a:set_opt('tabwidth', 7)
             assert(a:opt('tabwidth') == 7)
             assert(b:opt('tabwidth') ~= 7)"
        ),
    );
    sync(&mut editor);
    assert_eq!(doc(&editor, first).options().tab_width(), 7);
    assert_ne!(doc(&editor, second).options().tab_width(), 7);
}

#[test]
fn buffer_show_makes_a_background_buffer_active() {
    let (_dir, mut editor, first, second) = background_file();
    assert_eq!(editor.active_document_id().get(), second);
    lua_ok(&editor, &format!("rift.buf({first}):show()"));
    sync(&mut editor);
    assert_eq!(editor.active_document_id().get(), first);
    lua_ok(
        &editor,
        &format!("assert(not pcall(function() rift.buf({second}):show(9999) end))"),
    );
}

#[test]
fn buffer_find_reports_positions_text_and_captures() {
    let (_dir, editor, id) = file_buffer("one two\nthree two\nTWO\n");
    lua_ok(
        &editor,
        &format!(
            "local b = rift.buf({id})
             local m = b:find('two')
             assert(#m == 2)
             assert(m[1].start.row == 1 and m[1].start.col == 4 and m[1].stop.col == 7)
             assert(m[1].text == 'two' and m[2].start.row == 2 and m[2].start.col == 6)
             assert(#b:find('two', {{ ignore_case = true }}) == 3)
             assert(#b:find('two', {{ limit = 1 }}) == 1)
             local rows = b:find('two', {{ range = {{ start = {{ row = 2, col = 0 }}, stop = {{ row = 3, col = 0 }} }} }})
             assert(#rows == 1 and rows[1].start.row == 2)
             local c = b:find('t.ree', {{ regex = true }})
             assert(#c == 1 and #c[1].captures == 0 and c[1].text == 'three')
             assert(#b:find('t.o', {{ regex = true }}) == 2)
             assert(#b:find('t.o') == 0)"
        ),
    );
}

#[test]
fn buffer_find_whole_word_and_misuse() {
    let (_dir, editor, id) = file_buffer("cat concat cat_x cat\n");
    lua_ok(
        &editor,
        &format!(
            "local b = rift.buf({id})
             assert(#b:find('cat') == 4)
             assert(#b:find('cat', {{ whole_word = true }}) == 2)
             for _, call in ipairs({{
               function() b:find('') end,
               function() b:find('x', {{ bogus = true }}) end,
               function() b:find('(', {{ regex = true }}) end,
             }}) do
               assert(not pcall(call))
             end"
        ),
    );
}

#[test]
fn buffer_replace_rewrites_regex_matches_as_one_undo_step() {
    let (_dir, mut editor, id) = file_buffer("a-1 b-2\nc-3\n");
    lua_ok(
        &editor,
        &format!(
            "local b = rift.buf({id})
             local n = b:replace('[a-z]-[0-9]', '<\\\\0>', {{ regex = true }})
             assert(n == 3, n)
             assert(b:text() == '<a-1> <b-2>\\n<c-3>\\n')"
        ),
    );
    sync(&mut editor);
    assert_eq!(text(&editor, id), "<a-1> <b-2>\n<c-3>\n");
    lua_ok(&editor, &format!("rift.buf({id}):undo()"));
    sync(&mut editor);
    assert_eq!(text(&editor, id), "a-1 b-2\nc-3\n");
}

#[test]
fn buffer_replace_is_literal_by_default_and_rejects_bad_escapes() {
    let (_dir, mut editor, id) = file_buffer("a.b a.b\n");
    lua_ok(
        &editor,
        &format!(
            "local b = rift.buf({id})
             assert(b:replace('a.b', '\\\\1') == 2)
             assert(b:text() == '\\\\1 \\\\1\\n')
             assert(not pcall(function() b:replace('1', '\\\\q', {{ regex = true }}) end))
             local ok, err = pcall(function() b:replace('1', '\\\\1', {{ regex = true }}) end)
             assert(not ok and tostring(err):find('not supported yet'), tostring(err))"
        ),
    );
    sync(&mut editor);
    assert_eq!(text(&editor, id), "\\1 \\1\n");
}
