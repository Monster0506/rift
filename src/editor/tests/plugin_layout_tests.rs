use super::{lua_editor, lua_ok};
use crate::split::tree::SplitNode;

#[test]
fn layout_tracks_nested_splits_and_closed_windows_after_mutations() {
    let mut editor = lua_editor("one\n");
    lua_ok(
        &editor,
        "_G.original = rift.win() \
         local root = rift.win.layout() \
         assert(root.win == _G.original and root.direction == nil) \
         _G.right = _G.original:split({dir = 'right', size = 17}) \
         assert(rift.win.layout().win == _G.original)",
    );
    editor.apply_plugin_mutations();
    editor.update_lua_state();
    lua_ok(
        &editor,
        "local root = rift.win.layout() \
         assert(root.direction == 'vertical' and root.first.win == _G.original) \
         assert(root.second.win == _G.right and _G.right:is_valid()) \
         _G.bottom = _G.right:split({dir = 'down', size = 5}) \
         assert(rift.win.layout().second.win == _G.right)",
    );
    editor.apply_plugin_mutations();
    editor.update_lua_state();

    let SplitNode::Split { ratio, second, .. } = editor.split_tree.root() else {
        panic!("expected vertical split");
    };
    let SplitNode::Split {
        ratio: nested_ratio,
        ..
    } = second.as_ref()
    else {
        panic!("expected horizontal split");
    };
    assert_ne!(*ratio, 0.5);
    assert_ne!(*nested_ratio, 0.5);
    lua_ok(
        &editor,
        &format!(
            "local root = rift.win.layout() \
             assert(root.direction == 'vertical' and root.ratio == {ratio:?}) \
             assert(root.first.win == _G.original) \
             assert(root.second.direction == 'horizontal' and root.second.ratio == {nested_ratio:?}) \
             assert(root.second.first.win == _G.right and root.second.second.win == _G.bottom) \
             assert(_G.original:is_valid() and _G.right:is_valid() and _G.bottom:is_valid()) \
             _G.right:close()"
        ),
    );
    editor.apply_plugin_mutations();
    editor.update_lua_state();
    lua_ok(
        &editor,
        "local root = rift.win.layout() \
         assert(root.direction == 'vertical' and root.first.win == _G.original) \
         assert(root.second.win == _G.bottom and root.second.direction == nil) \
         assert(not _G.right:is_valid() and root.second.win:is_valid())",
    );
}

#[test]
fn layout_updates_stored_ratio_after_resize_and_equalize() {
    let mut editor = lua_editor("one\n");
    super::do_vsplit(&mut editor);
    super::do_resize_pane(&mut editor, 8);
    editor.update_lua_state();
    let SplitNode::Split { ratio, .. } = editor.split_tree.root() else {
        panic!("expected split");
    };
    assert_ne!(*ratio, 0.5);
    lua_ok(
        &editor,
        &format!("assert(rift.win.layout().ratio == {ratio:?}) rift.win.equalize()"),
    );
    editor.apply_plugin_mutations();
    editor.update_lua_state();
    let SplitNode::Split { ratio, .. } = editor.split_tree.root() else {
        panic!("expected split");
    };
    lua_ok(
        &editor,
        &format!("assert(rift.win.layout().ratio == {ratio:?})"),
    );
    assert_eq!(*ratio, 0.5);
}
