use super::config::LspCapability;
use super::protocol::{normalize_uri, path_to_uri, uri_to_path, PositionEncoding};
use super::LspManager;
use std::path::Path;

pub(crate) struct ClientView {
    pub(crate) id: u64,
    pub(crate) language: String,
    pub(crate) name: String,
    pub(crate) root: Option<String>,
    pub(crate) initialized: bool,
    pub(crate) encoding: PositionEncoding,
    pub(crate) capabilities: Vec<LspCapability>,
}

impl LspManager {
    pub(crate) fn client_views(&self) -> Vec<ClientView> {
        let mut views: Vec<ClientView> = self
            .clients
            .iter()
            .map(|(language, client)| {
                let declared = self
                    .registered_servers
                    .get(language)
                    .map(|server| server.capabilities.clone())
                    .filter(|declared| !declared.is_empty());
                ClientView {
                    id: client.id,
                    language: language.clone(),
                    name: self.server_names.get(language).unwrap_or(language).clone(),
                    root: client.root_uri.as_deref().map(|uri| {
                        uri_to_path(uri).map_or_else(
                            || uri.to_owned(),
                            |path| path.to_string_lossy().into_owned(),
                        )
                    }),
                    initialized: client.initialized,
                    encoding: self
                        .position_encodings
                        .get(language)
                        .copied()
                        .unwrap_or_default(),
                    capabilities: declared.unwrap_or_else(|| LspCapability::ALL.to_vec()),
                }
            })
            .collect();
        views.sort_by_key(|view| view.id);
        views
    }

    pub(crate) fn client_id_for_path(&self, path: &Path) -> Option<u64> {
        let language = &self
            .open_docs
            .get(&normalize_uri(&path_to_uri(path)))?
            .language;
        self.clients.get(language).map(|client| client.id)
    }
}
