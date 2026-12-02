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
fn search_pattern_round_trips_through_the_editor() {
    let mut editor = lua_editor("one needle\n");
    run_lua(&mut editor, "rift.search.set_pattern('needle')");
    assert_eq!(editor.state.last_search_query.as_deref(), Some("needle"));

    editor.update_lua_state();
    assert!(lua_holds(&editor, "rift.search.pattern() == 'needle'"));

    run_lua(&mut editor, "rift.search.set_pattern(nil)");
    assert_eq!(editor.state.last_search_query, None);
    editor.update_lua_state();
    assert!(lua_holds(&editor, "rift.search.pattern() == nil"));
}

#[test]
fn set_pattern_raises_search_changed_for_plugins() {
    let mut editor = lua_editor("one needle\n");
    run_lua(
        &mut editor,
        "rift.event.on('SearchChanged', function() _G.changes = (_G.changes or 0) + 1 end)
         rift.search.set_pattern('needle')
         rift.search.set_pattern('needle')",
    );
    editor.tick().unwrap();
    assert!(lua_holds(&editor, "_G.changes == 1"));
}

#[test]
fn ui_redraw_requests_a_full_frame() {
    let mut editor = lua_editor("text\n");
    editor.scheduler.frame_request = crate::editor::scheduler::FrameRequest::None;
    run_lua(&mut editor, "rift.ui.redraw()");
    assert!(editor.scheduler.frame_request == crate::editor::scheduler::FrameRequest::Full);
}
