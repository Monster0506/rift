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
fn empty_buffer_has_exactly_one_addressable_position() {
    let editor = lua_editor("");
    lua_ok(
        &editor,
        "local r, c = rift.get_cursor() assert(r == 1 and c == 0, r .. ':' .. c) \
         rift.set_cursor(1, 0) \
         assert(not pcall(rift.set_cursor, 1, 1)) \
         assert(not pcall(rift.set_cursor, 2, 0))",
    );
}

#[test]
fn byte_columns_exclude_crlf_terminator() {
    let editor = lua_editor("ab\r\ncd\r\n");
    lua_ok(
        &editor,
        "rift.set_cursor(1, 2) \
         local _, c = rift.get_cursor() assert(c == 2, c) \
         assert(not pcall(rift.set_cursor, 1, 3)) \
         rift.set_cursor(2, 2) \
         local r2, c2 = rift.get_cursor() assert(r2 == 2 and c2 == 2, r2 .. ':' .. c2)",
    );
}

#[test]
fn byte_columns_count_multibyte_characters_as_bytes() {
    let editor = lua_editor("héllo\n");
    lua_ok(
        &editor,
        "rift.set_cursor(1, 3) \
         local r, c = rift.get_cursor() assert(r == 1 and c == 3, r .. ':' .. c) \
         assert(not pcall(rift.set_cursor, 1, 2)) \
         rift.set_cursor(1, 6) \
         local _, end_col = rift.get_cursor() assert(end_col == 6, end_col) \
         assert(not pcall(rift.set_cursor, 1, 7))",
    );
}

#[test]
fn creation_quota_allows_32_buffers_per_sync_then_raises() {
    let editor = lua_editor("x\n");
    lua_ok(
        &editor,
        "for i = 1, 32 do rift.create_scratch_buf('s' .. i, {}) end \
         local ok, err = pcall(rift.create_scratch_buf, 's33', {}) \
         assert(not ok and tostring(err):find('cannot create more than 32 buffers'), tostring(err))",
    );
}
