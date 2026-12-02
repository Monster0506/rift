use super::common::*;
use super::*;
use crate::document::ops::{Edit, EditSource};
use crate::plugin::events::EventPayload;
use crate::plugin::PluginMutation;
use crate::test_utils::MockTerminal;
use std::sync::{Arc, Mutex};

fn record(editor: &mut Editor<MockTerminal>, name: &'static str) -> Arc<Mutex<Vec<EventPayload>>> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = seen.clone();
    editor
        .plugin_host
        .on(name, move |event| sink.lock().unwrap().push(event.clone()));
    seen
}

fn settled(text: &str) -> Editor<MockTerminal> {
    let mut editor = create_editor_sized(24, 80);
    load_text(&mut editor, text);
    editor.update_and_render().unwrap();
    editor
}

#[test]
fn ex_undo_and_redo_raise_text_changed() {
    let mut editor = settled("abc");
    editor
        .active_document()
        .edit(Edit::type_text("x"), EditSource::User)
        .unwrap();
    editor.update_and_render().unwrap();
    let seen = record(&mut editor, "TextChanged");

    editor.execute_command_line("undo");
    editor.update_and_render().unwrap();
    editor.execute_command_line("redo");
    editor.update_and_render().unwrap();

    assert_eq!(seen.lock().unwrap().len(), 2);
}

#[test]
fn history_keys_report_the_same_boundaries_as_ex_commands() {
    let mut editor = editor_with_text("abc");

    press(&mut editor, &keys("u<C-r>"));

    let messages: Vec<_> = editor
        .state
        .notifications
        .iter_active()
        .map(|notification| notification.message.as_str())
        .collect();
    assert!(messages.contains(&"Already at oldest change"));
    assert!(messages.contains(&"Already at newest change"));
}

#[test]
fn plugin_edits_and_moves_raise_text_changed_and_cursor_moved() {
    let mut editor = settled("one\ntwo");
    let buf = editor.active_document().id;
    let texts = record(&mut editor, "TextChanged");
    let moves = record(&mut editor, "CursorMoved");

    editor
        .plugin_host
        .queue_mutation(PluginMutation::ReplaceText {
            buf,
            edits: vec![crate::document::ops::TextEdit {
                start: 7,
                end: 7,
                text: "\nthree".to_string(),
            }],
        });
    editor.apply_plugin_mutations();
    editor.update_and_render().unwrap();
    assert_eq!(texts.lock().unwrap().len(), 1);

    moves.lock().unwrap().clear();
    let win = editor.split_tree.focused_window_id().get();
    editor
        .plugin_host
        .queue_mutation(PluginMutation::SetWindowCursor { win, buf, chars: 0 });
    editor.apply_plugin_mutations();
    editor.update_and_render().unwrap();
    assert!(matches!(
        moves.lock().unwrap().as_slice(),
        [EventPayload::CursorMoved { row: 0, col: 0, .. }]
    ));
}

#[test]
fn search_jumps_raise_cursor_moved() {
    let mut editor = settled("hello world");
    let moves = record(&mut editor, "CursorMoved");

    feed_keys(&mut editor, "/world<CR>");
    editor.update_and_render().unwrap();

    assert!(matches!(
        moves.lock().unwrap().as_slice(),
        [EventPayload::CursorMoved { row: 0, col: 6, .. }]
    ));
}

#[test]
fn two_buffers_changed_in_one_frame_each_raise_text_changed() {
    let mut editor = settled("first");
    let first = editor.active_document().id;
    let mut second = crate::document::Document::new(editor.document_manager.next_id()).unwrap();
    let second_id = second.id;
    second
        .edit(Edit::type_text("second"), EditSource::User)
        .unwrap();
    editor.open_buffer(second, crate::document::manager::Placement::Background);
    editor.update_and_render().unwrap();
    let seen = record(&mut editor, "TextChanged");

    for id in [first, second_id] {
        editor
            .document_manager
            .get_document_mut(id)
            .unwrap()
            .edit(Edit::insert(0, "!"), EditSource::User)
            .unwrap();
    }
    editor.update_and_render().unwrap();

    let bufs: Vec<_> = seen
        .lock()
        .unwrap()
        .iter()
        .filter_map(|event| match event {
            EventPayload::TextChanged { buf, .. } => Some(*buf),
            _ => None,
        })
        .collect();
    assert_eq!(bufs, vec![first, second_id]);
}

#[cfg(feature = "lsp")]
#[test]
fn idle_frame_delivers_one_progress_event_per_server() {
    let mut editor = settled("text");
    let seen = record(&mut editor, "LspProgress");

    for language in ["rust", "python", "rust"] {
        crate::lsp::LspMessage::Progress {
            language: language.to_string(),
            report: crate::lsp::ProgressReport::default(),
        }
        .apply(&mut editor);
    }
    assert!(seen.lock().unwrap().is_empty());

    editor.tick().unwrap();

    let seen = seen.lock().unwrap();
    let languages: Vec<_> = seen
        .iter()
        .filter_map(|event| match event {
            EventPayload::LspProgress { language, .. } => Some(language.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(languages, ["rust", "python"]);
}

#[test]
fn banking_a_visual_selection_raises_selection_changed() {
    let mut editor = settled("hello world");
    let seen = record(&mut editor, "SelectionChanged");

    feed_keys(&mut editor, "vl<Esc>");
    editor.update_and_render().unwrap();

    assert!(!seen.lock().unwrap().is_empty());
}

#[test]
fn buffer_open_precedes_close_even_without_a_frame_between_them() {
    let mut editor = settled("first");
    let lifecycle = Arc::new(Mutex::new(Vec::new()));
    for name in ["BufOpen", "BufClose"] {
        let sink = lifecycle.clone();
        editor.plugin_host.on(name, move |event| {
            if let EventPayload::BufOpen { buf, .. } | EventPayload::BufClose { id: buf, .. } =
                event
            {
                sink.lock().unwrap().push((name, *buf));
            }
        });
    }
    let doc = crate::document::Document::new(editor.document_manager.next_id()).unwrap();
    let buf = editor.open_buffer(doc, crate::document::manager::Placement::Background);
    editor
        .close_buffer(buf, crate::document::manager::RemovalIntent::Force)
        .unwrap();

    assert_eq!(
        *lifecycle.lock().unwrap(),
        [("BufOpen", buf), ("BufClose", buf)]
    );
}

#[cfg(feature = "plugins")]
mod cost {
    use super::*;
    use crate::mode::Mode;

    fn lua_editor() -> Editor<MockTerminal> {
        let editor = settled("one\ntwo");
        editor.plugin_host.mark_lua_used();
        editor.update_lua_state();
        editor
    }

    fn lua(editor: &Editor<MockTerminal>, code: &str) {
        let error = editor.plugin_host.lua_exec(code);
        assert!(error.is_none(), "{error:?}");
    }

    #[test]
    fn an_event_without_handlers_does_not_sync_editor_state() {
        let mut editor = lua_editor();
        lua(&editor, "rift.event.on('BufEnter', function() end)");

        editor.set_mode(Mode::Insert);
        lua(
            &editor,
            "assert(rift.mode.get() == 'normal', rift.mode.get())",
        );

        lua(
            &editor,
            "rift.event.on('ModeChanged', function() _G.seen = rift.mode.get() end)",
        );
        editor.set_mode(Mode::Normal);
        lua(&editor, "assert(_G.seen == 'normal', tostring(_G.seen))");
    }

    #[test]
    fn an_event_without_handlers_queues_nothing_for_the_frame() {
        let mut editor = lua_editor();
        editor
            .active_document()
            .edit(Edit::type_text("x"), EditSource::User)
            .unwrap();
        editor.deliver_document_changes();
        assert!(editor.frame_events.is_empty());

        lua(&editor, "rift.event.on('CursorMoved', function() end)");
        editor
            .active_document()
            .edit(Edit::type_text("y"), EditSource::User)
            .unwrap();
        editor.deliver_document_changes();
        assert_eq!(editor.frame_events.len(), 1);
    }

    #[test]
    fn a_cursor_hold_handler_keeps_cursor_moves_tracked() {
        let mut editor = lua_editor();
        let far = crate::time::Instant::now() + std::time::Duration::from_secs(3600);
        let held = |editor: &mut Editor<MockTerminal>| {
            editor
                .plugin_host
                .take_due_cursor_hold(far)
                .map(|(_, row, col)| (row, col))
        };
        editor
            .active_document()
            .edit(Edit::type_text("x"), EditSource::User)
            .unwrap();
        editor.deliver_document_changes();
        editor.dispatch_frame_events();
        assert_eq!(held(&mut editor), Some((0, 0)));

        lua(&editor, "rift.event.on('CursorHold', function() end)");
        editor
            .active_document()
            .edit(Edit::type_text("y"), EditSource::User)
            .unwrap();
        editor.deliver_document_changes();
        editor.dispatch_frame_events();
        assert_eq!(held(&mut editor), Some((0, 2)));
    }
}
