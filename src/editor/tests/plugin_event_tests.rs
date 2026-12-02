use super::common::*;

#[test]
fn buf_rename_fires_with_the_old_and_new_path_when_a_save_changes_the_path() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first.txt");
    let second = dir.path().join("second.txt");
    std::fs::write(&first, "text\n").unwrap();
    let mut editor = create_editor();
    editor.plugin_host.mark_lua_used();
    editor.execute_command_line(&format!(":e {}", first.display()));
    drain_jobs(&mut editor);
    editor.update_lua_state();
    let err = editor.plugin_host.lua_exec(
        "_G.renames = {}
         rift.event.on('BufRename', function(ev)
           _G.renames[#_G.renames + 1] = { old = ev.old, new = ev.new }
         end)",
    );
    assert!(err.is_none(), "{err:?}");

    editor.execute_command_line(&format!(":w {}", second.display()));
    drain_jobs(&mut editor);

    editor.update_lua_state();
    let err = editor.plugin_host.lua_exec(
        "assert(#_G.renames == 1, #_G.renames)
         assert(_G.renames[1].old:find('first.txt', 1, true), tostring(_G.renames[1].old))
         assert(_G.renames[1].new:find('second.txt', 1, true), tostring(_G.renames[1].new))",
    );
    assert!(err.is_none(), "{err:?}");
}
