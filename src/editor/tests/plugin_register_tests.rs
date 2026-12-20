use super::common::*;
use super::*;
use crate::test_utils::MockTerminal;

fn lua_editor(text: &str) -> Editor<MockTerminal> {
    #[cfg(feature = "system_clipboard")]
    crate::clipboard::set_test_clipboard(Ok(None));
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
fn reg_lists_read_only_mark_positions_after_named_registers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("marks.txt");
    std::fs::write(&path, "one\ntwo\n").unwrap();
    let mut editor = lua_editor("");
    open_and_load(&mut editor, &path);
    lua_ok(
        &editor,
        "assert(rift.reg.get('A') == nil and #rift.reg.list() == 0)",
    );
    for key in keys("jll'A") {
        editor.handle_key_press(key);
    }
    editor.update_lua_state();
    lua_ok(
        &editor,
        "local mark = rift.reg.get('A')
         assert(mark.kind == 'position' and mark.text:match('marks%.txt:2:3$'), mark.text)
         rift.reg.set('z', 'last')
         rift.reg.set('a', 'first')
         local rows = rift.reg.list()
         assert(rows[1].name == 'a' and rows[2].name == 'z')
         assert(rows[3].name == 'A' and rows[3].kind == 'position' and rows[3].text == mark.text)",
    );
    editor.apply_plugin_mutations();
    editor.update_lua_state();
    assert!(
        lua_err(&editor, "rift.reg.set('A', '', 'position')").contains("register A is read-only")
    );
    lua_ok(
        &editor,
        "local rows = rift.reg.list()
         assert(rows[1].name == 'a' and rows[2].name == 'z' and rows[3].name == 'A')
         assert(rift.reg.get('A').text:match('marks%.txt:2:3$'))",
    );
}

#[cfg(feature = "system_clipboard")]
#[test]
fn system_register_in_lua_tracks_local_writes_and_external_changes_without_touching_the_ring() {
    let mut editor = lua_editor("x\n");
    lua_ok(
        &editor,
        "rift.reg.set('+', 'one', 'line')
        assert(rift.reg.get('+').text == 'one\\n')
        assert(rift.clipboard.system.get() == 'one\\n')
        local rows = rift.reg.list()
        assert(rows[1].name == '+' and rows[1].kind == 'line')",
    );
    editor.apply_plugin_mutations();
    for key in keys("\"+p") {
        editor.handle_key_press(key);
    }
    assert_eq!(editor.active_document().buffer().to_string(), "x\none\n");
    assert!(editor.clipboard_ring.most_recent().is_none());
    crate::clipboard::set_test_clipboard(Ok(Some("a\r\nb".into())));
    lua_ok(
        &editor,
        "local clip = rift.reg.get('+')
        assert(clip.text == 'a\\nb' and clip.kind == 'char')
        rift.clipboard.system.set('two')
        assert(rift.reg.get('+').text == 'two')
        rift.reg.set('+', '')
        assert(rift.reg.get('+') == nil)",
    );
    editor.apply_plugin_mutations();
    assert!(crate::clipboard::read_system_clip().unwrap().is_none());
}

#[cfg(feature = "system_clipboard")]
#[test]
fn system_register_reads_the_last_queued_write_even_after_refreshing_the_os_clipboard() {
    let mut editor = lua_editor("x");
    crate::clipboard::set_test_clipboard(Ok(Some("external".into())));
    lua_ok(
        &editor,
        "rift.reg.set('+', 'first')
        rift.clipboard.system.set('last')
        assert(rift.clipboard.system.refresh() == 'external')
        assert(rift.reg.get('+').text == 'last')
        assert(rift.reg.list()[1].text == 'last')",
    );
    editor.apply_plugin_mutations();
    lua_ok(&editor, "assert(rift.reg.get('+').text == 'last')");
}

#[cfg(not(feature = "system_clipboard"))]
#[test]
fn lua_system_register_reports_missing_clipboard_support() {
    let editor = lua_editor("x");
    lua_ok(&editor, "assert(rift.reg.get('+') == nil)");
    assert!(lua_err(&editor, "rift.reg.set('+', 'x')").contains("not available"));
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
            "rift.reg.set: register A is read-only",
        ),
        (
            "rift.reg.set('*', 'x')",
            "rift.reg.set: no register named \"*\"",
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
