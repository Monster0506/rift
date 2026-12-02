use super::common::*;
use crate::keymap::trie::MatchResult;
use crate::keymap::KeyContext;

#[test]
fn rift_map_with_an_unknown_action_id_raises_and_binds_nothing() {
    let mut editor = editor_with_text("hello\n");
    let err = editor
        .plugin_host
        .lua_exec("rift.map.set('n', '<F9>', 'editor:sav')")
        .expect("rift.map accepted an unknown action id");
    assert!(err.contains("unknown action: editor:sav"), "{err}");
    editor.apply_plugin_mutations();
    assert!(matches!(
        editor.keymap.lookup(KeyContext::Normal, &keys("<F9>")),
        MatchResult::None
    ));
}

fn lua_ok(editor: &mut super::Editor<KeyQueue>, code: &str) {
    let err = editor.plugin_host.lua_exec(code);
    assert!(err.is_none(), "{err:?}");
    editor.apply_plugin_mutations();
}

#[test]
fn rift_map_runs_plugin_actions_and_functions_until_unload() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let path = dir.path().join("mapper.lua");
    std::fs::write(
        &path,
        r"
        _G.mapper_hits = {}
        rift.action.register{ id = 'mapper.hit', run = function() table.insert(mapper_hits, 'action') end }
        rift.map.set('n', '<F7>', 'mapper.hit')
        rift.map.set('n', '<F8>', function() table.insert(mapper_hits, 'fn') end)
        ",
    )
    .expect("write failed");

    let mut editor = editor_with_text("hello\n");
    let err = editor.plugin_host.lua_load_file(&path);
    assert!(err.is_none(), "{err:?}");
    editor.apply_plugin_mutations();

    press(&mut editor, &keys("<F7>"));
    press(&mut editor, &keys("<F8>"));
    lua_ok(&mut editor, "rift.action.run('mapper.hit')");
    lua_ok(
        &mut editor,
        "assert(table.concat(mapper_hits, ',') == 'action,fn,action', table.concat(mapper_hits, ','))",
    );

    lua_ok(&mut editor, "rift.plugin.unload('mapper')");
    for seq in ["<F7>", "<F8>"] {
        assert!(
            matches!(
                editor.keymap.lookup(KeyContext::Normal, &keys(seq)),
                MatchResult::None
            ),
            "{seq} still mapped after unload"
        );
        press(&mut editor, &keys(seq));
    }
    lua_ok(
        &mut editor,
        "assert(#rift.action.list('mapper.') == 0 and #mapper_hits == 3)",
    );
}

#[test]
fn action_run_and_kind_mapping_reject_unknown_action_ids() {
    let mut editor = editor_with_text("hello\n");
    for code in [
        "rift.action.run('editor:nromal')",
        "rift.map.set('n', 'x', 'nonsense', { kind = 'probe' })",
    ] {
        let err = editor.plugin_host.lua_exec(code).expect(code);
        assert!(err.contains("unknown action"), "{code}: {err}");
    }
    editor.apply_plugin_mutations();
}

#[test]
fn rift_map_binds_visual_and_operator_pending_modes() {
    use crate::action::{Action, EditorAction, Motion};

    let mut editor = editor_with_text("hello\n");
    lua_ok(
        &mut editor,
        "rift.map.set('v', '<F6>', 'editor:redraw')
         rift.map.set('operator_pending', '<F6>', 'editor:move:line:end')",
    );
    let sequence = keys("<F6>");
    assert_eq!(
        editor.keymap.lookup(KeyContext::Visual, &sequence),
        MatchResult::Exact(&Action::Editor(EditorAction::Redraw))
    );
    assert_eq!(
        editor.keymap.lookup(KeyContext::OperatorPending, &sequence),
        MatchResult::Exact(&Action::Editor(EditorAction::Move(Motion::EndOfLine)))
    );
    lua_ok(
        &mut editor,
        "rift.map.del('visual', '<F6>') rift.map.del('o', '<F6>')",
    );
    for context in [KeyContext::Visual, KeyContext::OperatorPending] {
        assert_eq!(editor.keymap.lookup(context, &sequence), MatchResult::None);
    }
}

#[test]
fn lua_win_navigate_focuses_the_adjacent_split() {
    let mut editor = editor_with_text("hello\n");
    let left = editor.split_tree.focused_window_id();
    editor.execute_command_line("vsplit");
    assert_ne!(editor.split_tree.focused_window_id(), left);

    lua_ok(&mut editor, "rift.win.navigate('left')");

    assert_eq!(editor.split_tree.focused_window_id(), left);
}
