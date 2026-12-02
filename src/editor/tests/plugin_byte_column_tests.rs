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
