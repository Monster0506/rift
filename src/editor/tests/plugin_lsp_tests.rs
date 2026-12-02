use super::common::*;
use super::*;
use crate::test_utils::MockTerminal;

fn run_lua(editor: &mut Editor<MockTerminal>, code: &str) {
    editor.call_plugins(|editor| {
        let error = editor.plugin_host.lua_exec(code);
        assert!(error.is_none(), "{error:?}");
    });
}

#[test]
fn plugins_read_and_replace_location_list_entries() {
    use crate::lsp::protocol::{LspLocation, LspPosition, LspRange};

    let mut editor = create_editor();
    let original = editor.active_document_id().get();
    let location = |line| LspLocation {
        uri: "file:///example.txt".to_string(),
        range: LspRange {
            start: LspPosition { line, character: 2 },
            end: LspPosition { line, character: 3 },
        },
    };
    editor.handle_goto_result(&[location(1), location(5)]);
    let id = editor
        .panel_layout_of(super::PanelKind::LocationList)
        .unwrap()
        .dir_doc_id;
    editor.plugin_host.mark_lua_used();
    run_lua(
        &mut editor,
        &format!(
            r"
            local b = rift.buf({})
            local old = b:location_list()
            assert(#old == 2 and old[1].line == 1 and old[1].col == 2)
            local replacement = {{{{ uri = 'file:///other.txt', line = 8, col = 4, display = 'result' }}}}
            b:set_location_list(replacement)
            assert(b:location_list()[1].line == 8)
            local ok = pcall(b.set_location_list, b, {{{{ uri = '', line = 0, col = 0, display = 'bad\nrow' }}}})
            assert(not ok and b:location_list()[1].line == 8)
            assert(not pcall(rift.buf({original}).location_list, rift.buf({original})))
            ",
            id.get()
        ),
    );
    let doc = editor.document_manager.get_document(id).unwrap();
    let entries = doc.location_list_entries().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].uri, "file:///other.txt");
    assert_eq!(entries[0].line, 8);
    assert_eq!(entries[0].col, 4);
    assert_eq!(doc.buffer().to_string(), "result");

    run_lua(
        &mut editor,
        &format!(
            "local b = rift.buf({}) b:set_location_list({{{{ uri = 'file:///other.txt', line = 9, col = 4, display = 'result' }}}})",
            id.get()
        ),
    );
    run_lua(
        &mut editor,
        &format!(
            "assert(rift.buf({}):location_list()[1].line == 9)",
            id.get()
        ),
    );
    run_lua(
        &mut editor,
        &format!("rift.buf({}):set_location_list({{}})", id.get()),
    );
    run_lua(
        &mut editor,
        &format!("assert(#rift.buf({}):location_list() == 0)", id.get()),
    );
}

#[test]
fn clients_snapshot_lists_running_clients_with_their_open_buffers() {
    let dir = tempfile::tempdir().unwrap();
    let served = dir.path().join("served.rs");
    let other = dir.path().join("other.txt");
    std::fs::write(&served, "fn main() {}\n").unwrap();
    std::fs::write(&other, "text\n").unwrap();

    let mut editor = create_editor();
    open_and_load(&mut editor, &served);
    let served_id = editor.active_document_id().get();
    open_and_load(&mut editor, &other);
    let other_id = editor.active_document_id().get();
    let _wire = editor.lsp_manager.capture_wire_requests(&[&served]);
    editor.plugin_host.mark_lua_used();

    run_lua(
        &mut editor,
        &format!(
            r"
            local all = rift.lsp.clients()
            assert(#all == 1, 'clients')
            assert(all[1].language == 'wire-test' and all[1].state == 'starting')
            assert(all[1].encoding == 'utf-16' and all[1].name == 'wire-test')
            assert(#rift.lsp.clients({{ buf = {served_id} }}) == 1, 'served')
            assert(#rift.lsp.clients({{ buf = {other_id} }}) == 0, 'other')
            "
        ),
    );
}
