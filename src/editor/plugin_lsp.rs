use super::Editor;
use crate::notification::NotificationType;
use crate::plugin::lua_host::LspClientInfo;
use crate::plugin::PluginMutation;
use crate::term::TerminalBackend;
use std::time::Duration;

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

    pub(super) fn apply_lsp_mutation(&mut self, mutation: PluginMutation) {
        match mutation {
            PluginMutation::LspRequest {
                token,
                client,
                method,
                params,
                timeout_ms,
            } => {
                let timeout = timeout_ms.map(Duration::from_millis);
                if let Err(error) = self
                    .lsp_manager
                    .plugin_request(client, token, method, params, timeout)
                {
                    self.call_plugins(|editor| {
                        editor.plugin_host.deliver_lsp_response(token, Err(error));
                    });
                }
            }
            PluginMutation::LspNotify {
                client,
                method,
                params,
            } => {
                if let Err(error) = self.lsp_manager.plugin_notify(client, method, params) {
                    self.notify(NotificationType::Warning, format!("lsp notify: {error}"));
                }
            }
            PluginMutation::LspCancel { token } => self.lsp_manager.cancel_plugin_request(token),
            PluginMutation::LspSubscribe { method } => {
                self.lsp_manager.subscribe_notifications(method);
            }
            _ => self.report_misrouted(),
        }
    }
}
