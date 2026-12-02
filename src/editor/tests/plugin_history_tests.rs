use super::common::{create_editor, load_text};
use super::*;
use crate::action::{Action, EditorAction};
use crate::test_utils::MockTerminal;

fn lua_editor() -> Editor<MockTerminal> {
    let mut editor = create_editor();
    load_text(&mut editor, "one\n");
    editor.plugin_host.mark_lua_used();
    editor.update_lua_state();
    editor
}

fn lua_ok(editor: &Editor<MockTerminal>, code: &str) {
    let error = editor.plugin_host.lua_exec(code);
    assert!(error.is_none(), "{error:?}");
}

fn apply_lua(editor: &mut Editor<MockTerminal>, code: &str) {
    lua_ok(editor, code);
    editor.apply_plugin_mutations();
    editor.update_lua_state();
}

#[test]
fn lua_callbacks_have_distinct_undo_steps_even_in_one_mutation_batch() {
    let mut editor = lua_editor();
    lua_ok(
        &editor,
        "local b = rift.buf()
         b:insert({ row = 1, col = 0 }, 'A')
         b:insert({ row = 1, col = 1 }, 'B')",
    );
    lua_ok(&editor, "rift.buf():insert({ row = 1, col = 2 }, 'C')");
    editor.apply_plugin_mutations();

    editor.do_undo(None);
    assert_eq!(editor.active_document().buffer().to_string(), "ABone\n");
    editor.do_undo(None);
    assert_eq!(editor.active_document().buffer().to_string(), "one\n");
}

#[test]
fn lua_callbacks_inside_insert_share_the_users_step() {
    let mut editor = lua_editor();
    editor.handle_action(&Action::Editor(EditorAction::EnterInsertMode));
    editor.handle_action(&Action::Editor(EditorAction::InsertChar('A')));
    editor.update_lua_state();
    apply_lua(&mut editor, "rift.buf():insert({ row = 1, col = 1 }, 'B')");
    apply_lua(&mut editor, "rift.buf():insert({ row = 1, col = 2 }, 'C')");
    editor.handle_action(&Action::Editor(EditorAction::EnterNormalMode));
    assert_eq!(editor.active_document().buffer().to_string(), "ABCone\n");

    editor.do_undo(None);
    assert_eq!(editor.active_document().buffer().to_string(), "one\n");
}

#[test]
fn undo_join_joins_the_next_changed_group_only() {
    let mut editor = lua_editor();
    apply_lua(&mut editor, "rift.buf():insert({ row = 1, col = 0 }, 'A')");
    apply_lua(
        &mut editor,
        "local b = rift.buf()
         b:undo_join()
         b:insert({ row = 1, col = 1 }, '')",
    );
    apply_lua(
        &mut editor,
        "local b = rift.buf()
         b:insert({ row = 1, col = 1 }, 'B')
         b:insert({ row = 1, col = 2 }, 'C')",
    );
    apply_lua(&mut editor, "rift.buf():insert({ row = 1, col = 3 }, 'D')");

    editor.do_undo(None);
    assert_eq!(editor.active_document().buffer().to_string(), "ABCone\n");
    editor.do_undo(None);
    assert_eq!(editor.active_document().buffer().to_string(), "one\n");
    editor.do_redo(None);
    assert_eq!(editor.active_document().buffer().to_string(), "ABCone\n");
}

#[test]
fn undo_join_keeps_the_saved_state_reachable() {
    let mut editor = lua_editor();
    apply_lua(&mut editor, "rift.buf():insert({ row = 1, col = 0 }, 'A')");
    let saved = editor.active_document().history.current_seq();
    editor.active_document().mark_as_saved(saved);
    apply_lua(
        &mut editor,
        "local b = rift.buf()
         b:undo_join()
         b:insert({ row = 1, col = 1 }, 'B')",
    );

    editor.do_undo(None);
    assert_eq!(editor.active_document().buffer().to_string(), "Aone\n");
    assert!(editor.active_document().history.is_at_saved());
}

#[test]
fn undo_tree_reports_both_branches_and_the_saved_node_after_queued_edits() {
    let mut editor = lua_editor();
    apply_lua(&mut editor, "rift.buf():insert({ row = 1, col = 0 }, 'A')");
    apply_lua(&mut editor, "rift.buf():insert({ row = 1, col = 1 }, 'B')");
    let saved = editor.active_document().history.current_seq();
    editor.active_document().mark_as_saved(saved);
    apply_lua(&mut editor, "rift.buf():undo()");
    apply_lua(
        &mut editor,
        "local b = rift.buf()
         b:undo_join()
         b:insert({ row = 1, col = 1 }, 'C')
         b:undo_tree(function(err, nodes)
           _G.history_error = err
           _G.history_nodes = nodes
           _G.tree_text = b:text()
         end)
         assert(_G.history_nodes == nil)",
    );
    apply_lua(
        &mut editor,
        "assert(_G.history_error == nil, tostring(_G.history_error))
         assert(_G.tree_text == 'ACone\\n', _G.tree_text)
         local root, common, saved, current = table.unpack(_G.history_nodes)
         assert(#_G.history_nodes == 4)
         assert(root.seq == 0 and root.parent == nil)
         assert(common.parent == root.seq)
         assert(saved.parent == common.seq and current.parent == common.seq)
         assert(saved.saved and not saved.current and current.current and not current.saved)
         assert(not root.current and not root.saved and not common.current and not common.saved)
         assert(math.type(current.time) == 'integer')
         rift.buf():undo_goto(saved.seq)",
    );
    assert_eq!(editor.active_document().buffer().to_string(), "ABone\n");
}
