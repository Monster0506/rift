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

fn run_lua(editor: &mut Editor<MockTerminal>, code: &str) {
    let err = editor.plugin_host.lua_exec(code);
    assert!(err.is_none(), "{err:?}");
    editor.apply_plugin_mutations();
}

fn lua_holds(editor: &Editor<MockTerminal>, condition: &str) -> bool {
    editor
        .plugin_host
        .lua_exec(&format!("assert({condition})"))
        .is_none()
}

#[test]
fn schedule_runs_after_the_callbacks_queued_writes_have_applied() {
    let mut editor = lua_editor("before\n");
    run_lua(
        &mut editor,
        "rift.buf():set_lines(1, 1, { 'after' })
         rift.schedule(function() _G.seen = rift.buf():lines(1, 1)[1] end)
         _G.seen_now = rift.buf():lines(1, 1)[1]",
    );
    assert!(lua_holds(&editor, "_G.seen == nil"));

    editor.tick().unwrap();

    assert!(lua_holds(
        &editor,
        "_G.seen == 'after' and _G.seen_now == 'after'"
    ));
}
