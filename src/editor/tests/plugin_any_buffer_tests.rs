use super::common::*;
use super::*;
use crate::document::ops::{CursorCause, Edit, EditSource};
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

fn doc_mut(editor: &mut Editor<MockTerminal>, id: u64) -> &mut crate::document::Document {
    editor
        .document_manager
        .get_document_mut(DocumentId::new(id))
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
             local n = b:replace('([a-z])-([0-9])', '<\\\\2/\\\\1/\\\\0>', {{ regex = true }})
             assert(n == 3, n)
             assert(b:text() == '<1/a/a-1> <2/b/b-2>\\n<3/c/c-3>\\n')"
        ),
    );
    sync(&mut editor);
    assert_eq!(text(&editor, id), "<1/a/a-1> <2/b/b-2>\n<3/c/c-3>\n");
    lua_ok(&editor, &format!("rift.buf({id}):undo()"));
    sync(&mut editor);
    assert_eq!(text(&editor, id), "a-1 b-2\nc-3\n");
}

#[test]
fn buffer_regex_captures_keep_full_buffer_context_and_optional_group_indices() {
    let (_dir, mut editor, id) = file_buffer("é:aaa é:bb\nxx\n");
    lua_ok(
        &editor,
        &format!(
            r"local b = rift.buf({id})
              local pattern = [[(?<=é:)(a)?([ab])\2]]
              local opts = {{ regex = true }}
              local rows = b:find(pattern, opts)
              assert(#rows == 2)
              assert(rows[1].start.col == 3 and rows[1].text == 'aaa')
              assert(rows[1].captures[1] == 'a' and rows[1].captures[2] == 'a')
              assert(rows[2].captures[1] == nil and rows[2].captures[2] == 'b')
              assert(b:replace(pattern, [[<\2\1>]], opts) == 2)"
        ),
    );
    sync(&mut editor);
    assert_eq!(text(&editor, id), "é:<aa> é:<b>\nxx\n");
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
             assert(not ok and tostring(err):find('no capture group 1'), tostring(err))"
        ),
    );
    sync(&mut editor);
    assert_eq!(text(&editor, id), "\\1 \\1\n");
}

#[test]
fn reads_target_a_background_buffer() {
    use crate::annotations::{kind::Kind, Anchor, Annotation, AnnotationOwner};

    let (_dir, mut editor, first, second) = background_file();
    let target = doc_mut(&mut editor, first);
    target.edit(Edit::type_text(">"), EditSource::User).unwrap();
    target.set_cursor(9, CursorCause::User).unwrap();
    target.set_option("tabwidth", Some("8")).unwrap();
    target.set_option("line_ending", Some("crlf")).unwrap();
    let mark = target
        .annotations
        .add(Annotation::new(
            Kind::new("probe.mark"),
            Anchor::range(1, 4),
            AnnotationOwner::User,
        ))
        .get();
    editor.update_lua_state();

    lua_ok(
        &editor,
        &format!(
            "local b, active = rift.buf({first}), rift.buf()
             assert(active.id == {second} and not b:info().current)
             assert(table.concat(b:lines(), '|') == '>alpha|beta' and active:line() == 'second')
             local hit = b:find('beta')[1]
             assert(hit.start.row == 2 and hit.start.col == 0 and #active:find('beta') == 0)
             local info = b:info()
             assert(info.line_count == 2 and info.kind == 'file' and info.path:match('first%.txt$'))
             assert(info.dirty and info.can_undo and not info.can_redo and info.line_ending == 'crlf')
             assert(active:info().path == nil and active:info().line_count == 1)
             assert(b:opt('tabwidth') == 8 and active:opt('tabwidth') ~= 8)
             assert(b:annotations({{ id = {mark} }})[1].kind == 'probe.mark')
             assert(#active:annotations({{ id = {mark} }}) == 0)
             assert(#b:annotations({{ pos = {{ row = 1, col = 2 }} }}) == 1)
             assert(#b:annotations({{ range = {{ start = {{ row = 1, col = 0 }}, stop = {{ row = 2, col = 2 }} }} }}) == 1)
             assert(#b:annotations({{ kind = 'probe.' }}) == 1)
             assert(b:line(2) == 'beta' and b:word_at({{ row = 2, col = 2 }}) == 'beta')"
        ),
    );
}

#[test]
fn writes_target_a_background_buffer_and_read_back_in_the_same_call() {
    let (_dir, mut editor, first, second) = background_file();
    let foreground = doc(&editor, second);
    let (tab, ending) = (
        foreground.options().tab_width(),
        foreground.options().line_ending(),
    );
    lua_ok(
        &editor,
        &format!(
            r"
            local b, active = rift.buf({first}), rift.buf()
            b:insert({{ row = 1, col = 0 }}, '>')
            b:append({{ 'trash' }})
            b:set_lines(2, 2, {{ 'BETA!' }})
            b:delete({{ start = {{ row = 2, col = 1 }}, stop = {{ row = 2, col = 3 }} }})
            assert(b:line(2) == 'BA!')
            b:set_lines(2, 2, {{ 'beta' }})
            b:set_lines(-1, -1, {{}})
            b:set_opt('line_ending', 'crlf')
            b:set_opt('tabwidth', 8)
            _G.kept = b:annotate({{ kind = 'probe.mark', row = 1 }})
            b:update_annotation(_G.kept, {{ visible = false }})
            local gone = b:annotate({{ kind = 'probe.gone', row = 1 }})
            b:unannotate({{ id = gone }})
            b:annotate({{ kind = 'probe.cleared', row = 1 }})
            b:unannotate({{ kind = 'probe.cleared' }})
            assert(table.concat(b:lines(), '|') == '>alpha|beta')
            local info = b:info()
            assert(info.dirty and info.can_undo and not info.can_redo)
            assert(b:opt('line_ending') == 'crlf' and b:opt('tabwidth') == 8)
            assert(b:annotations({{ id = _G.kept }})[1].visible == false)
            assert(#b:annotations({{ id = gone }}) == 0 and #b:annotations({{ kind = 'probe.cleared' }}) == 0)
            assert(active:text() == 'second' and #active:annotations({{ kind = 'probe.' }}) == 0)
            "
        ),
    );
    sync(&mut editor);

    assert_eq!(editor.active_document_id().get(), second);
    assert_eq!(text(&editor, first), ">alpha\nbeta");
    assert_eq!(text(&editor, second), "second");
    assert_eq!(doc(&editor, first).options().tab_width(), 8);
    assert_eq!(doc(&editor, first).options().line_ending().name(), "crlf");
    assert_eq!(doc(&editor, second).options().tab_width(), tab);
    assert_eq!(doc(&editor, second).options().line_ending(), ending);
    lua_ok(
        &editor,
        &format!(
            "local kept = rift.buf({first}):annotations({{ kind = 'probe.' }})
             assert(#kept == 1 and kept[1].id == _G.kept and not kept[1].visible)
             assert(#rift.buf():annotations({{ kind = 'probe.' }}) == 0)"
        ),
    );
}

#[test]
fn unknown_buffer_id_raises_and_queues_nothing() {
    let (_dir, editor, _, second) = background_file();
    lua_ok(
        &editor,
        &format!(
            "for _, call in ipairs({{
                 function() return rift.buf(999) end,
                 function() rift.win():set_buf(999) end,
                 function() rift.diagnostic.get({{ buf = 999 }}) end,
             }}) do
                 local ok, err = pcall(call)
                 assert(not ok and tostring(err):find('no open buffer 999'), tostring(err))
             end
             assert(rift.buf().id == {second})"
        ),
    );
    assert!(!editor.plugin_host.has_queued_mutations());
}

#[test]
fn insert_into_a_read_only_background_buffer_is_refused() {
    let (_dir, mut editor, first, second) = background_file();
    doc_mut(&mut editor, first).set_read_only(true);
    editor.update_lua_state();
    lua_ok(
        &editor,
        &format!(
            "local b = rift.buf({first})
             assert(b:info().read_only)
             b:insert({{ row = 1, col = 0 }}, 'x')
             assert(b:line(1) == 'alpha')"
        ),
    );
    sync(&mut editor);
    assert_eq!(editor.active_document_id().get(), second);
    assert_eq!(text(&editor, first), "alpha\nbeta");
}

#[test]
fn rejected_background_write_is_repaired_when_the_batch_finishes() {
    let (_dir, mut editor, first, _) = background_file();
    doc_mut(&mut editor, first).set_read_only(true);
    lua_ok(
        &editor,
        &format!(
            "local b = rift.buf({first})
             b:delete({{ start = {{ row = 1, col = 1 }}, stop = {{ row = 1, col = 2 }} }})
             assert(b:line(1) == 'apha')"
        ),
    );
    editor.apply_plugin_mutations();
    assert_eq!(text(&editor, first), "alpha\nbeta");
    lua_ok(
        &editor,
        &format!("assert(rift.buf({first}):line(1) == 'alpha')"),
    );
}

#[test]
fn set_buffer_var_targets_the_handle_captured_before_showing_another_buffer() {
    let (_dir, mut editor, first, second) = background_file();
    lua_ok(
        &editor,
        &format!("rift.buf():set_var('probe', 'queued') rift.buf({first}):show()"),
    );
    sync(&mut editor);
    assert_eq!(editor.active_document_id().get(), first);
    lua_ok(
        &editor,
        &format!("assert(rift.buf():var('probe') == nil and rift.buf({second}):var('probe') == 'queued')"),
    );
}

#[test]
fn plugin_replace_lines_is_undone_as_one_edit() {
    let (_dir, mut editor, first, _) = background_file();
    lua_ok(
        &editor,
        &format!("rift.buf({first}):set_lines(1, 1, {{ 'changed', 'added' }})"),
    );
    sync(&mut editor);
    assert_eq!(text(&editor, first), "changed\nadded\nbeta");

    lua_ok(&editor, &format!("rift.buf({first}):undo()"));
    sync(&mut editor);
    assert_eq!(text(&editor, first), "alpha\nbeta");
}

#[test]
fn saving_a_background_buffer_writes_its_file_without_switching_windows() {
    let (_dir, mut editor, first, second) = background_file();
    let path = doc(&editor, first).path().unwrap().to_path_buf();
    let win = editor.split_tree.focused_window_id();
    lua_ok(
        &editor,
        &format!(
            "local b = rift.buf({first})
             b:insert({{ row = 1, col = 0 }}, 'saved ')
             b:save()"
        ),
    );
    sync(&mut editor);
    drain_jobs(&mut editor);
    assert_eq!(std::fs::read_to_string(path).unwrap(), "saved alpha\nbeta");
    assert_eq!(editor.active_document_id().get(), second);
    assert_eq!(editor.split_tree.focused_window_id(), win);
    assert_eq!(text(&editor, second), "second");
}

#[test]
fn reloading_a_background_buffer_updates_only_its_document() {
    let (_dir, mut editor, first, second) = background_file();
    let path = doc(&editor, first).path().unwrap();
    std::fs::write(path, "reloaded").unwrap();
    lua_ok(
        &editor,
        &format!("rift.buf({first}):reload({{ force = true }})"),
    );
    sync(&mut editor);
    drain_jobs(&mut editor);
    assert_eq!(text(&editor, first), "reloaded");
    assert_eq!(text(&editor, second), "second");
    assert_eq!(editor.active_document_id().get(), second);
}

#[test]
fn native_background_save_keeps_the_foreground_buffer_visible_to_hooks() {
    use crate::document::{manager::Placement, ops::ContentKind, Document};
    use crate::wrap::RangeKind;

    let (_dir, mut editor, _, foreground) = background_file();
    editor.clipboard_ring.push_str("old", RangeKind::Charwise);
    editor.clipboard_ring.push_str("new", RangeKind::Charwise);
    let target = editor.document_manager.next_id();
    let mut clipboard = Document::new_clipboard(target).unwrap();
    clipboard.populate_clipboard_buffer(editor.clipboard_ring.entries());
    clipboard.replace_content("[0]", ContentKind::Render);
    lua_ok(
        &editor,
        &format!(
            "rift.event.on('BufOpen', function(ev)
               if ev.buf.id == {} then _G.save_focus = rift.buf() end
             end)",
            target.get()
        ),
    );
    editor.open_buffer(clipboard, Placement::Background);
    editor.update_lua_state();
    lua_ok(&editor, &format!("rift.buf({}):save()", target.get()));
    sync(&mut editor);

    assert_eq!(ring_text(&editor, 0).as_deref(), Some("new"));
    assert_eq!(editor.clipboard_ring.len(), 1);
    lua_ok(
        &editor,
        &format!("assert(_G.save_focus.id == {foreground}, tostring(_G.save_focus))"),
    );
}

#[test]
fn native_reload_refreshes_the_requested_messages_buffer() {
    use crate::document::{manager::Placement, Document};

    let (_dir, mut editor, _, foreground) = background_file();
    let first = Document::new_messages(editor.document_manager.next_id(), false).unwrap();
    let first = editor.open_buffer(first, Placement::Background);
    let second = Document::new_messages(editor.document_manager.next_id(), false).unwrap();
    let second = editor.open_buffer(second, Placement::Background);
    let first_before = text(&editor, first.get());
    editor.notify(
        crate::notification::NotificationType::Info,
        "native reload probe",
    );
    editor.update_lua_state();
    lua_ok(
        &editor,
        &format!("rift.buf({}):reload({{ force = true }})", second.get()),
    );
    sync(&mut editor);

    assert_eq!(text(&editor, first.get()), first_before);
    assert!(text(&editor, second.get()).contains("native reload probe"));
    assert_eq!(editor.active_document_id().get(), foreground);
}

#[test]
fn closing_a_background_buffer_preserves_the_focused_window_and_cursor() {
    let (_dir, mut editor, first, second) = background_file();
    let win = editor.split_tree.focused_window_id();
    doc_mut(&mut editor, second)
        .set_cursor(3, CursorCause::User)
        .unwrap();
    lua_ok(
        &editor,
        &format!("rift.buf({first}):close({{ force = true }})"),
    );
    sync(&mut editor);
    assert!(editor
        .document_manager
        .get_document(DocumentId::new(first))
        .is_none());
    assert_eq!(editor.split_tree.focused_window_id(), win);
    assert_eq!(editor.active_document_id().get(), second);
    assert_eq!(doc(&editor, second).buffer().cursor(), 3);
    assert_eq!(text(&editor, second), "second");
}

#[test]
fn decoration_queued_for_a_closed_buffer_logs_the_drop() {
    use crate::document::manager::RemovalIntent;
    use crate::notification::MessageEntry;

    let (_dir, mut editor, first, _) = background_file();
    lua_ok(&editor, &format!("_G.held = rift.buf({first})"));
    editor
        .close_buffer(DocumentId::new(first), RemovalIntent::Force)
        .unwrap();
    lua_ok(
        &editor,
        "_G.held:decorate('probe', { start = { row = 1, col = 0 }, stop = { row = 1, col = 1 } }, 'error')",
    );
    editor.apply_plugin_mutations();
    let expected = format!("plugin annotation edit skipped: buffer {first} is closed");
    assert!(editor.state.notifications.message_log().iter().any(
        |entry| matches!(entry, MessageEntry::Notification { message, .. } if message == &expected)
    ));
}

#[test]
fn a_new_fixed_read_only_buffer_rejects_projected_writes() {
    let (_dir, mut editor, _, _) = background_file();
    lua_ok(
        &editor,
        "local opts = { read_only = 'fixed_readonly', on_close = function() end }
         rift.buf.kind_register('locked', opts)
         opts.read_only = 'writable'
         local b = rift.buf.create({ kind = 'locked', lines = { 'original' } })
         assert(b:info().read_only)
         b:insert({ row = 1, col = 0 }, 'X')
         assert(b:text() == 'original')",
    );
    editor.apply_plugin_mutations();
    let id = editor.active_document_id().get();
    assert!(doc(&editor, id).is_read_only());
    assert_eq!(text(&editor, id), "original");
}

#[test]
fn created_buffer_handles_support_immediate_reads_and_edits() {
    let (_dir, mut editor, _, _) = background_file();
    lua_ok(
        &editor,
        "rift.buf.kind_register('created', { on_close = function() end })",
    );
    sync(&mut editor);
    lua_ok(
        &editor,
        "local c = rift.buf.create({ kind = 'created', title = 'created title', lines = { 'one', 'two' }, vars = { probe = 'value' } })
         local s = rift.buf.create({ scratch = true, name = 'scratch title', lines = { 'scratch' } })
         _G.created, _G.scratch = c, s
         assert(c ~= s and c:info().kind == 'created')
         assert(c:var('probe') == 'value' and c:var('title') == 'created title' and c:line(2) == 'two')
         c:insert({ row = 1, col = 0 }, '>')
         assert(c:line(1) == '>one' and s:text() == 'scratch')
         local seen = {}
         for _, b in ipairs(rift.buf.list()) do seen[b] = true end
         assert(seen[c] and seen[s])",
    );
    sync(&mut editor);
    lua_ok(
        &editor,
        "assert(rift.buf(_G.created.id) == _G.created and _G.created:text() == '>one\\ntwo')
         assert(rift.buf() == _G.scratch and _G.scratch:text() == 'scratch')",
    );
}

#[test]
fn nested_buf_open_cannot_steal_a_queued_creations_id() {
    let (dir, mut editor, _, _) = background_file();
    let path = dir.path().join("nested.txt");
    std::fs::write(&path, "nested file").unwrap();
    lua_ok(
        &editor,
        &format!(
            "rift.event.on('BufOpen', function()
               if not _G.nested then _G.nested = rift.buf.open([[{}]]) end
             end)
             _G.a = rift.buf.create({{ scratch = true, lines = {{ 'alpha' }} }})
             _G.b = rift.buf.create({{ scratch = true, lines = {{ 'beta' }} }})",
            path.display()
        ),
    );
    sync(&mut editor);
    drain_jobs(&mut editor);
    editor.update_lua_state();
    lua_ok(
        &editor,
        "assert(_G.a ~= _G.nested and _G.b ~= _G.nested and _G.a ~= _G.b)
         assert(_G.a:text() == 'alpha' and _G.b:text() == 'beta' and _G.nested:text() == 'nested file')",
    );
}

#[test]
fn thirty_third_buffer_creation_fails_without_losing_the_first_thirty_two() {
    let (_dir, mut editor, _, _) = background_file();
    lua_ok(
        &editor,
        "local buffers = {}
         for i = 1, 32 do buffers[i] = rift.buf.create({ scratch = true, name = 'pool', lines = { tostring(i) } }) end
         _G.buffers = buffers
         local current = rift.buf()
         local ok, err = pcall(rift.buf.create, { scratch = true, lines = { 'overflow' } })
         assert(not ok and tostring(err):find('creation quota exceeded'), tostring(err))
         assert(rift.buf() == current)",
    );
    sync(&mut editor);
    lua_ok(
        &editor,
        "for i, b in ipairs(_G.buffers) do assert(b:text() == tostring(i)) end
         rift.buf.create({ scratch = true, lines = { 'refilled' } })",
    );
    sync(&mut editor);
    assert_eq!(editor.active_document().buffer().to_string(), "refilled");
}

#[test]
fn closed_buffer_handle_raises_on_methods() {
    let (_dir, mut editor, first, _) = background_file();
    lua_ok(
        &editor,
        &format!("_G.stale = rift.buf({first}) _G.stale:close()"),
    );
    sync(&mut editor);
    lua_ok(
        &editor,
        &format!(
            "local b = _G.stale
             assert(not b:is_valid())
             for _, method in ipairs({{ b.lines, b.info, b.close, b.save, b.reload, b.show }}) do
                 local ok, err = pcall(method, b)
                 assert(not ok and tostring(err):find('buffer {first} is closed'), tostring(err))
             end"
        ),
    );
}
