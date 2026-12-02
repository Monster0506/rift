use super::common::*;
use crate::document::ops::{Edit, EditSource};
use crate::editor::Editor;
use crate::key::InputEvent;
use crate::mode::Mode;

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

fn lua_editor(text: &str) -> Editor<KeyQueue> {
    let editor = editor_with_text(text);
    editor.plugin_host.mark_lua_used();
    editor.update_lua_state();
    editor
}

fn lua_ok<T: crate::term::TerminalBackend>(editor: &mut Editor<T>, code: &str) {
    let err = editor.plugin_host.lua_exec(code);
    assert!(err.is_none(), "{err:?}");
    editor.apply_plugin_mutations();
    editor.update_lua_state();
}

#[test]
fn text_changed_reports_source_and_the_ordered_changes() {
    let mut editor = lua_editor("abc\n");
    lua_ok(
        &mut editor,
        "_G.seen = {}
         rift.event.on('TextChanged', function(ev)
           local first = ev.changes[1]
           _G.seen[#_G.seen + 1] = {
             source = ev.source, count = #ev.changes, truncated = ev.truncated,
             old = first and first.old_text, new = first and first.new_text,
             row = first and first.start.row, col = first and first.start.col,
             stop_col = first and first.new_stop.col,
           }
         end)",
    );
    let doc = editor.active_document();
    doc.edit(Edit::insert(1, "XY"), EditSource::User).unwrap();
    doc.edit(Edit::delete(0..1), EditSource::User).unwrap();
    editor.deliver_frame_events();
    lua_ok(&mut editor, "rift.buf():insert({ row = 1, col = 0 }, 'P')");
    editor.deliver_frame_events();
    lua_ok(
        &mut editor,
        "assert(#_G.seen == 2, #_G.seen)
         local user, plugin = _G.seen[1], _G.seen[2]
         assert(user.source == 'user' and user.count == 2 and not user.truncated)
         assert(user.old == '' and user.new == 'XY' and user.row == 1 and user.col == 1 and user.stop_col == 3)
         assert(plugin.source == 'plugin:user' or plugin.source == 'user', plugin.source)
         assert(plugin.count == 1 and plugin.new == 'P' and plugin.col == 0)",
    );
}

#[test]
fn text_changed_source_filter_selects_plugin_edits() {
    let mut editor = lua_editor("abc\n");
    lua_ok(
        &mut editor,
        "_G.hits = 0
         rift.event.on('TextChanged', function() _G.hits = _G.hits + 1 end, { source = 'user' })",
    );
    editor
        .active_document()
        .edit(Edit::insert(0, "Z"), EditSource::User)
        .unwrap();
    editor.deliver_frame_events();
    lua_ok(&mut editor, "assert(_G.hits == 1, _G.hits)");
}

#[test]
fn buf_modified_set_fires_when_the_dirty_state_flips() {
    let mut editor = lua_editor("abc\n");
    lua_ok(
        &mut editor,
        "_G.flips = {}
         rift.event.on('BufModifiedSet', function(ev) _G.flips[#_G.flips + 1] = ev.modified end)",
    );
    editor
        .active_document()
        .edit(Edit::insert(0, "Z"), EditSource::User)
        .unwrap();
    editor.deliver_frame_events();
    editor
        .active_document()
        .edit(Edit::insert(0, "Y"), EditSource::User)
        .unwrap();
    editor.deliver_frame_events();
    editor.do_undo(Some(2));
    editor.deliver_frame_events();
    lua_ok(
        &mut editor,
        "assert(#_G.flips == 2 and _G.flips[1] == true and _G.flips[2] == false)",
    );
}

#[test]
fn cmdline_events_follow_the_prompt_lifecycle() {
    let mut editor = lua_editor("abc\n");
    lua_ok(
        &mut editor,
        "_G.log = {}
         rift.event.on('CmdlineEnter', function(ev) _G.log[#_G.log + 1] = 'enter:' .. ev.type end)
         rift.event.on('CmdlineChanged', function(ev) _G.log[#_G.log + 1] = 'changed:' .. ev.text end)
         rift.event.on('CmdlineLeave', function(ev) _G.log[#_G.log + 1] = 'leave:' .. ev.type .. ':' .. ev.text end)",
    );
    press(&mut editor, &keys(":ab<Esc>"));
    lua_ok(
        &mut editor,
        "assert(table.concat(_G.log, ',') == 'enter:command,changed:a,changed:ab,leave:command:ab', table.concat(_G.log, ','))",
    );
}

#[test]
fn cmdline_execute_pre_can_cancel_the_command() {
    let mut editor = lua_editor("abc\n");
    lua_ok(
        &mut editor,
        "rift.event.on('CmdlineExecutePre', function(ev)
           if ev.line == 'noop' then ev.cancel('blocked') end
         end)",
    );
    press(&mut editor, &keys(":noop<Enter>"));
    assert_eq!(editor.mode(), Mode::Command);
    press(&mut editor, &keys("<Esc>"));
    assert_eq!(editor.mode(), Mode::Normal);
}

#[test]
fn focus_events_follow_the_terminal_focus() {
    let mut editor = lua_editor("abc\n");
    lua_ok(
        &mut editor,
        "_G.log = {}
         rift.event.on('FocusLost', function() _G.log[#_G.log + 1] = 'lost' end)
         rift.event.on('FocusGained', function() _G.log[#_G.log + 1] = 'gained' end)",
    );
    send_events(
        &mut editor,
        [InputEvent::Focus(false), InputEvent::Focus(true)],
    );
    lua_ok(
        &mut editor,
        "assert(table.concat(_G.log, ',') == 'lost,gained', table.concat(_G.log, ','))",
    );
}

#[cfg(feature = "lsp")]
#[test]
fn diagnostics_changed_reports_counts_per_severity_for_the_open_buffer() {
    use crate::lsp::protocol::{path_to_uri, LspDiagnostic, LspPosition, LspRange};
    use crate::lsp::LspTarget;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("diag.txt");
    std::fs::write(&path, "one\ntwo\n").unwrap();
    let mut editor = create_editor();
    editor.plugin_host.mark_lua_used();
    editor.execute_command_line(&format!(":e {}", path.display()));
    drain_jobs(&mut editor);
    editor.update_lua_state();
    lua_ok(
        &mut editor,
        "_G.seen = {}
         rift.event.on('DiagnosticsChanged', function(ev)
           _G.seen[#_G.seen + 1] = { buf = ev.buf.id, e = ev.counts.error, w = ev.counts.warn, h = ev.counts.hint }
         end)",
    );
    let at = |line: u32| LspRange {
        start: LspPosition { line, character: 0 },
        end: LspPosition { line, character: 1 },
    };
    let diagnostic = |line: u32, severity: u32| LspDiagnostic {
        range: at(line),
        severity: Some(severity),
        message: "m".into(),
        source: None,
    };
    let id = editor.active_document_id().get();
    editor.lsp_diagnostics_msg(
        &path_to_uri(&path),
        None,
        &[diagnostic(0, 1), diagnostic(1, 2), diagnostic(1, 4)],
    );
    editor.deliver_frame_events();
    lua_ok(
        &mut editor,
        &format!(
            "assert(#_G.seen == 1)
             local ev = _G.seen[1]
             assert(ev.buf == {id} and ev.e == 1 and ev.w == 1 and ev.h == 1)"
        ),
    );
}
