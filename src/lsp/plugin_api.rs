use super::client::{LspClient, PluginRequest};
use super::config::LspCapability;
use super::protocol::{normalize_uri, path_to_uri, uri_to_path, PositionEncoding};
use super::{LspManager, LspMessage};
use serde_json::{json, Value};
use std::path::Path;
use std::time::{Duration, Instant};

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

    fn running_client(&mut self, id: u64) -> Result<&mut LspClient, String> {
        let client = self
            .clients
            .values_mut()
            .find(|client| client.id == id)
            .ok_or_else(|| format!("lsp client {id} is not running"))?;
        if client.initialized {
            Ok(client)
        } else {
            Err(format!("lsp client {id} is still starting"))
        }
    }

    pub(crate) fn plugin_request(
        &mut self,
        client: u64,
        token: u64,
        method: String,
        params: Value,
        timeout: Option<Duration>,
    ) -> Result<(), String> {
        let client = self.running_client(client)?;
        let id = client.send_request(method, params, None);
        if let Some(pending) = client.pending.get_mut(&id) {
            pending.plugin = Some(PluginRequest {
                token,
                deadline: timeout.map(|timeout| Instant::now() + timeout),
            });
        }
        Ok(())
    }

    pub(crate) fn plugin_notify(
        &mut self,
        client: u64,
        method: String,
        params: Value,
    ) -> Result<(), String> {
        self.running_client(client)?
            .send_notification(method, params);
        Ok(())
    }

    pub(crate) fn cancel_plugin_request(&mut self, token: u64) {
        for client in self.clients.values_mut() {
            let id = client
                .pending
                .iter()
                .find(|(_, pending)| pending.plugin.is_some_and(|plugin| plugin.token == token))
                .map(|(id, _)| *id);
            if let Some(id) = id {
                client.pending.remove(&id);
                client.send_notification("$/cancelRequest", json!({ "id": id }));
                return;
            }
        }
    }

    pub(crate) fn subscribe_notifications(&mut self, method: String) {
        self.notification_subscriptions.insert(method);
    }

    pub(super) fn forward_notification(
        &self,
        language: &str,
        method: &str,
        params: &Value,
        results: &mut Vec<LspMessage>,
    ) {
        if !self.notification_subscriptions.contains(method) {
            return;
        }
        if let Some(client) = self.clients.get(language) {
            results.push(LspMessage::ServerNotification {
                client: client.id,
                method: method.to_owned(),
                params: params.clone(),
            });
        }
    }

    pub(super) fn orphan_plugin_requests(&mut self, language: &str) {
        if let Some(client) = self.clients.get(language) {
            self.orphaned_plugin_requests.extend(
                client
                    .pending
                    .values()
                    .filter_map(|pending| pending.plugin)
                    .map(|plugin| plugin.token),
            );
        }
    }

    pub(super) fn expire_plugin_requests(&mut self, results: &mut Vec<LspMessage>) {
        let mut remaining = super::POLL_LIMIT;
        let count = self.orphaned_plugin_requests.len().min(remaining);
        remaining -= count;
        for token in self.orphaned_plugin_requests.drain(..count) {
            results.push(LspMessage::PluginResponse {
                token,
                result: Err("language server exited".to_owned()),
            });
        }
        let now = Instant::now();
        for client in self.clients.values_mut() {
            if remaining == 0 {
                break;
            }
            let expired: Vec<u64> = client
                .pending
                .iter()
                .filter(|(_, pending)| {
                    pending
                        .plugin
                        .and_then(|plugin| plugin.deadline)
                        .is_some_and(|deadline| deadline <= now && client.drained_through(deadline))
                })
                .map(|(id, _)| *id)
                .take(remaining)
                .collect();
            remaining -= expired.len();
            for id in expired {
                let Some(plugin) = client
                    .pending
                    .remove(&id)
                    .and_then(|pending| pending.plugin)
                else {
                    continue;
                };
                client.send_notification("$/cancelRequest", json!({ "id": id }));
                results.push(LspMessage::PluginResponse {
                    token: plugin.token,
                    result: Err("request timed out".to_owned()),
                });
            }
        }
    }
}
