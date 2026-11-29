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
