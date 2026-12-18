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

fn lua_ok(editor: &Editor<MockTerminal>, code: &str) {
    let err = editor.plugin_host.lua_exec(code);
    assert!(err.is_none(), "{err:?}");
}

fn lua_err(editor: &Editor<MockTerminal>, code: &str) -> String {
    editor
        .plugin_host
        .lua_exec(code)
        .expect("the call should fail")
        .to_string()
}

#[test]
fn reg_reads_named_numbered_and_unnamed_registers() {
    let mut editor = lua_editor("one\nalpha\n");
    for key in keys("j\"ayiwkyy") {
        editor.handle_key_press(key);
    }
    editor.update_lua_state();
    lua_ok(
        &editor,
        "local a = rift.reg.get('a')
         assert(a.text == 'alpha' and a.kind == 'char', a.text)
         assert(rift.reg.get('0').text == 'one\\n')
         assert(rift.reg.get('\"').kind == 'line')
         assert(rift.reg.get('b') == nil)
         local names = {}
         for _, entry in ipairs(rift.reg.list()) do names[#names + 1] = entry.name end
         assert(rift.reg.get('1').text == 'alpha')
         assert(table.concat(names) == '01a', table.concat(names))",
    );
}

#[test]
fn reg_set_writes_a_named_register_the_editor_can_put() {
    let dir = tempfile::tempdir().unwrap();
    let mut editor = lua_editor("x\n");
    editor.load_named_registers(dir.path().to_owned());
    lua_ok(
        &editor,
        "rift.reg.set('q', 'from lua\\r\\n')
         assert(rift.reg.get('q').text == 'from lua\\n')
         assert(rift.reg.get('q').kind == 'line')",
    );
    editor.apply_plugin_mutations();
    assert!(editor.clipboard_ring.most_recent().is_none());
    for key in keys("\"qp") {
        editor.handle_key_press(key);
    }
    assert_eq!(
        editor.active_document().buffer().to_string(),
        "x\nfrom lua\n"
    );
    editor.update_lua_state();
    lua_ok(&editor, "assert(rift.reg.get('q').text == 'from lua\\n')");

    let mut restarted = lua_editor("y\n");
    restarted.load_named_registers(dir.path().to_owned());
    restarted.update_lua_state();
    lua_ok(
        &restarted,
        "assert(rift.reg.get('q').text == 'from lua\\n') rift.reg.set('q', '')",
    );
    restarted.apply_plugin_mutations();
    let mut cleared = lua_editor("z\n");
    cleared.load_named_registers(dir.path().to_owned());
    cleared.update_lua_state();
    lua_ok(&cleared, "assert(rift.reg.get('q') == nil)");
}

#[test]
fn reg_set_refuses_read_only_and_unknown_registers() {
    let editor = lua_editor("x\n");
    for (code, want) in [
        (
            "rift.reg.set('0', 'x')",
            "rift.reg.set: register 0 is read-only",
        ),
        (
            "rift.reg.set('.', 'x')",
            "rift.reg.set: register . is read-only",
        ),
        (
            "rift.reg.set('A', 'x')",
            "rift.reg.set: no register named \"A\"",
        ),
        (
            "rift.reg.set('ab', 'x')",
            "rift.reg.set: register names are one character, got \"ab\"",
        ),
        (
            "rift.reg.set('a', 'x', 'diagonal')",
            "rift.reg.set: unknown kind \"diagonal\"",
        ),
    ] {
        let err = lua_err(&editor, code);
        assert!(err.contains(want), "{code}: {err}");
    }
}
