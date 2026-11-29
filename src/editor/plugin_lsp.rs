use super::Editor;
use crate::plugin::lua_host::LspClientInfo;
use crate::term::TerminalBackend;

impl<T: TerminalBackend> Editor<T> {
    pub(super) fn lua_lsp_clients(&self) -> Vec<LspClientInfo> {
        let views = self.lsp_manager.client_views();
        if views.is_empty() {
            return Vec::new();
        }
        let doc_clients: Vec<(u64, u64)> = self
            .document_manager
            .documents_iter()
            .filter_map(|doc| {
                let client = self.lsp_manager.client_id_for_path(doc.path()?)?;
                Some((client, doc.id.get()))
            })
            .collect();
        views
            .into_iter()
            .map(|view| LspClientInfo {
                buffers: doc_clients
                    .iter()
                    .filter(|(client, _)| *client == view.id)
                    .map(|(_, doc)| *doc)
                    .collect(),
                id: view.id,
                name: view.name,
                language: view.language,
                root: view.root,
                capabilities: view
                    .capabilities
                    .iter()
                    .map(|capability| capability.name())
                    .collect(),
                state: if view.initialized {
                    "running"
                } else {
                    "starting"
                },
                encoding: view.encoding.as_wire(),
            })
            .collect()
    }
}
