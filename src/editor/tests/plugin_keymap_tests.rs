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
