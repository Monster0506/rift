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
fn creation_quota_allows_32_buffers_per_sync_then_raises() {
    let editor = lua_editor("x\n");
    lua_ok(
        &editor,
        "for i = 1, 32 do rift.buf.create({ scratch = true, name = 's' .. i, lines = {} }) end \
         local ok, err = pcall(rift.buf.create, { scratch = true, name = 's33', lines = {} }) \
         assert(not ok and tostring(err):find('creation quota exceeded'), tostring(err))",
    );
}

#[test]
fn empty_buffer_has_exactly_one_addressable_position() {
    let editor = lua_editor("");
    lua_ok(
        &editor,
        "local w = rift.win()
         local p = w:cursor()
         assert(p.row == 1 and p.col == 0)
         w:set_cursor({ row = 1, col = 0 })
         assert(not pcall(w.set_cursor, w, { row = 1, col = 1 }))
         assert(not pcall(w.set_cursor, w, { row = 2, col = 0 }))",
    );
}

#[test]
fn byte_columns_exclude_crlf_terminator() {
    let editor = lua_editor("ab\r\ncd\r\n");
    lua_ok(
        &editor,
        "local w = rift.win()
         w:set_cursor({ row = 1, col = 2 })
         assert(w:cursor().col == 2)
         assert(not pcall(w.set_cursor, w, { row = 1, col = 3 }))
         w:set_cursor({ row = 2, col = 2 })
         local p = w:cursor()
         assert(p.row == 2 and p.col == 2)",
    );
}

#[test]
fn byte_columns_count_multibyte_characters_as_bytes() {
    let editor = lua_editor("héllo\n");
    lua_ok(
        &editor,
        "local w = rift.win()
         w:set_cursor({ row = 1, col = 3 })
         local p = w:cursor()
         assert(p.row == 1 and p.col == 3)
         assert(not pcall(w.set_cursor, w, { row = 1, col = 2 }))
         w:set_cursor({ row = 1, col = 6 })
         assert(w:cursor().col == 6)
         assert(not pcall(w.set_cursor, w, { row = 1, col = 7 }))",
    );
}
