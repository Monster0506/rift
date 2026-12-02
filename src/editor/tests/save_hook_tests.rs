use super::common::{create_editor, type_text};
use crate::editor::Editor;
use crate::test_utils::MockTerminal;
use crate::time::Instant;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn lua(editor: &Editor<MockTerminal>, code: &str) {
    let error = editor.plugin_host.lua_exec(code);
    assert!(error.is_none(), "{error:?}");
}

fn set_lua_path(editor: &Editor<MockTerminal>, key: &str, path: &Path) {
    let path = path.to_str().unwrap();
    lua(editor, &format!("_G.{key} = {path:?}"));
}

fn settle_saves(editor: &mut Editor<MockTerminal>) {
    while !editor.scheduler.running_file_saves.is_empty() {
        let msg = editor
            .job_manager
            .receiver()
            .recv_timeout(Duration::from_secs(2))
            .expect("save job did not settle");
        editor.handle_job_message(msg);
    }
}

fn editable_file() -> (tempfile::TempDir, PathBuf, Editor<MockTerminal>) {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.txt");
    std::fs::write(&source, "original").unwrap();
    let mut editor = create_editor();
    editor.active_document().set_path(&source);
    type_text(&mut editor, "updated");
    editor.plugin_host.mark_lua_used();
    editor.update_lua_state();
    (dir, source, editor)
}

#[test]
fn unnamed_save_uses_the_last_successful_hook_destination() {
    let dir = tempfile::tempdir().unwrap();
    let intermediate = dir.path().join("intermediate.txt");
    let destination = dir.path().join("destination.txt");
    let discarded = dir.path().join("discarded.txt");
    let mut editor = create_editor();
    type_text(&mut editor, "updated");
    let expected = editor.active_document().buffer().to_string();
    set_lua_path(&editor, "intermediate", &intermediate);
    set_lua_path(&editor, "destination", &destination);
    set_lua_path(&editor, "discarded", &discarded);
    lua(
        &editor,
        r"
        rift.event.on('BufSavePre', function(ev)
            assert(ev.path == nil)
            ev.set_path(intermediate)
            assert(ev.path == intermediate)
        end, { priority = 100 })
        rift.event.on('BufSavePre', function(ev)
            assert(ev.path == intermediate)
            ev.set_path(destination)
        end)
        rift.event.on('BufSavePre', function(ev)
            ev.set_path(discarded)
            error('do not use this path')
        end, { priority = -100 })
        rift.event.on('BufSavePost', function(ev) _G.saved_path = ev.path end)
        ",
    );

    editor.save_buffer(editor.active_document_id(), None, false);
    settle_saves(&mut editor);

    assert_eq!(std::fs::read_to_string(&destination).unwrap(), expected);
    assert!(!intermediate.exists() && !discarded.exists());
    assert_eq!(
        editor.active_document().path(),
        destination.canonicalize().ok().as_deref()
    );
    assert!(!editor.active_document().is_dirty());
    lua(&editor, "assert(saved_path:sub(-15) == 'destination.txt')");
}

#[test]
fn held_redirect_times_out_with_current_text_and_the_chosen_destination() {
    let (dir, source, mut editor) = editable_file();
    let destination = dir.path().join("destination.txt");
    set_lua_path(&editor, "destination", &destination);
    lua(
        &editor,
        r"
        rift.opt.set('plugins.hold_timeout_ms', 80)
        rift.event.on('BufSavePre', function(ev)
            _G.resume_save = assert(ev.hold())
            _G.set_late_path = ev.set_path
        end)
        rift.event.on('BufSavePre', function(ev)
            assert(ev.hold() == nil)
            ev.set_path(destination)
        end)
        ",
    );
    editor.apply_plugin_mutations();

    let before = Instant::now();
    editor.save_buffer(editor.active_document_id(), None, false);
    let after = Instant::now();
    assert!(!destination.exists());
    lua(
        &editor,
        "assert(not pcall(set_late_path, destination .. '.late'))",
    );
    type_text(&mut editor, " after hold");
    let expected = editor.active_document().buffer().to_string();

    assert!(!editor.expire_held_saves(before + Duration::from_millis(79)));
    assert!(editor.expire_held_saves(after + Duration::from_millis(80)));
    settle_saves(&mut editor);

    assert_eq!(std::fs::read_to_string(&source).unwrap(), "original");
    assert_eq!(std::fs::read_to_string(&destination).unwrap(), expected);
    lua(&editor, "assert(not resume_save())");
}

#[test]
fn held_redirect_requires_force_if_the_destination_appears() {
    let (dir, source, mut editor) = editable_file();
    let destination = dir.path().join("destination.txt");
    set_lua_path(&editor, "destination", &destination);
    lua(
        &editor,
        r"
        rift.event.on('BufSavePre', function(ev)
            ev.set_path(destination)
            _G.resume_save = assert(ev.hold())
        end)
        rift.event.on('BufSavePost', function() _G.post = true end)
        ",
    );
    let buf = editor.active_document_id();
    editor.save_buffer(buf, None, false);
    std::fs::write(&destination, "created while held").unwrap();
    lua(&editor, "assert(resume_save())");
    editor.apply_plugin_mutations();
    settle_saves(&mut editor);

    assert_eq!(
        std::fs::read_to_string(&destination).unwrap(),
        "created while held"
    );
    assert_eq!(
        editor.active_document().path(),
        source.canonicalize().ok().as_deref()
    );
    assert!(editor.active_document().is_dirty());
    lua(&editor, "assert(not post)");

    editor.save_buffer(buf, None, true);
    lua(&editor, "assert(resume_save())");
    editor.apply_plugin_mutations();
    settle_saves(&mut editor);

    assert_eq!(std::fs::read_to_string(&destination).unwrap(), "updated");
    assert_eq!(std::fs::read_to_string(&source).unwrap(), "original");
    lua(&editor, "assert(post)");
}

#[test]
fn failed_redirect_keeps_the_old_path_and_unsaved_edits() {
    let (dir, source, mut editor) = editable_file();
    let destination = dir.path().join("missing").join("destination.txt");
    set_lua_path(&editor, "destination", &destination);
    lua(
        &editor,
        r"
        rift.event.on('BufSavePre', function(ev) ev.set_path(destination) end)
        rift.event.on('BufSavePost', function() _G.post = true end)
        ",
    );

    editor.save_buffer(editor.active_document_id(), None, false);
    settle_saves(&mut editor);

    assert!(!destination.exists());
    assert_eq!(
        editor.active_document().path(),
        source.canonicalize().ok().as_deref()
    );
    assert!(editor.active_document().is_dirty());
    lua(&editor, "assert(not post)");
}

#[test]
fn no_hooks_allows_a_pre_hook_to_cancel_format_and_save_again() {
    let (dir, source, mut editor) = editable_file();
    let destination = dir.path().join("destination.txt");
    let discarded = dir.path().join("discarded.txt");
    set_lua_path(&editor, "destination", &destination);
    set_lua_path(&editor, "discarded", &discarded);
    lua(
        &editor,
        r"
        rift.event.on('BufSavePre', function(ev)
            _G.pre_count = (_G.pre_count or 0) + 1
            ev.set_path(discarded)
            assert(ev.cancel())
            ev.buf:append({ 'formatted' })
            ev.buf:save({ path = destination, no_hooks = true })
        end)
        rift.event.on('BufSavePost', function() _G.post = true end)
        ",
    );

    editor.save_buffer(editor.active_document_id(), None, false);
    settle_saves(&mut editor);

    assert!(std::fs::read_to_string(&destination)
        .unwrap()
        .contains("formatted"));
    assert_eq!(std::fs::read_to_string(&source).unwrap(), "original");
    assert!(!discarded.exists());
    assert_eq!(
        editor.active_document().path(),
        destination.canonicalize().ok().as_deref()
    );
    lua(&editor, "assert(pre_count == 1 and not post)");
}

#[test]
fn no_hooks_supersedes_a_held_redirect() {
    let (dir, source, mut editor) = editable_file();
    let destination = dir.path().join("destination.txt");
    set_lua_path(&editor, "destination", &destination);
    lua(
        &editor,
        r"
        rift.event.on('BufSavePre', function(ev)
            ev.set_path(destination)
            _G.resume_save = assert(ev.hold())
        end)
        rift.event.on('BufSavePost', function() _G.post = true end)
        ",
    );
    editor.save_buffer(editor.active_document_id(), None, false);
    lua(&editor, "rift.buf():save({ no_hooks = true })");
    editor.apply_plugin_mutations();
    settle_saves(&mut editor);

    assert_eq!(std::fs::read_to_string(&source).unwrap(), "updated");
    assert!(!destination.exists());
    lua(&editor, "assert(not post and not resume_save())");
}
