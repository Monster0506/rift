pub(crate) mod broker;
mod client;
pub(crate) mod config;
#[cfg(feature = "plugins")]
pub(crate) mod plugin_api;
pub(crate) mod protocol;

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ops::Bound::{Excluded, Included, Unbounded};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use client::{LspClient, RawLspMessage};
use protocol::{
    normalize_uri, path_to_uri, ClientCapabilities, CodeActionContext, CodeActionParams,
    DidChangeTextDocumentParams, DidCloseTextDocumentParams, DidOpenTextDocumentParams,
    DidSaveTextDocumentParams, DocumentFormattingParams, FormattingOptions, GeneralCapabilities,
    InitializeParams, LspPosition, LspRange, ReferenceContext, ReferenceParams, RenameParams,
    TextDocumentClientCapabilities, TextDocumentContentChangeEvent, TextDocumentIdentifier,
    TextDocumentItem, TextDocumentPositionParams, TextDocumentSyncClientCapabilities,
    VersionedTextDocumentIdentifier, WindowCapabilities,
};
use serde_json::Value;

#[cfg_attr(not(feature = "plugins"), allow(dead_code))]
#[derive(Debug, Clone, Default)]
pub struct ProgressReport {
    pub token: String,
    pub title: String,
    pub message: Option<String>,
    pub percentage: Option<u32>,
}

impl ProgressReport {
    fn from_value(token: &str, value: &Value) -> Self {
        let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_string);
        Self {
            token: token.trim_matches('"').to_string(),
            title: text("title").unwrap_or_default(),
            message: text("message"),
            percentage: value
                .get("percentage")
                .and_then(Value::as_u64)
                .and_then(|p| u32::try_from(p).ok()),
        }
    }
}

/// A processed LSP message delivered to the editor.
#[derive(Debug)]
pub(crate) enum LspMessage {
    Diagnostics {
        uri: String,
        /// Document version the server analyzed, when it reports one.
        version: Option<i64>,
        diagnostics: Vec<protocol::LspDiagnostic>,
    },
    /// `uri` on request results is the normalized URI the request was issued for.
    GotoDefinitionResult {
        locations: Vec<protocol::LspLocation>,
        uri: String,
    },
    ReferencesResult {
        locations: Vec<protocol::LspLocation>,
        uri: String,
    },
    HoverResult {
        contents: String,
        uri: String,
    },
    RenameResult {
        workspace_edit: Value,
    },
    FormattingResult {
        uri: String,
        edits: Vec<protocol::LspTextEdit>,
    },
    CodeActionResult {
        /// Full action objects (title, edit, command) from the server.
        actions: Vec<serde_json::Value>,
        uri: String,
    },
    /// Result of a codeAction/resolve with the edit populated.
    CodeActionResolved {
        action: serde_json::Value,
    },
    /// Server-initiated `workspace/applyEdit` (already acknowledged on the wire).
    ApplyWorkspaceEdit {
        edit: serde_json::Value,
    },
    /// The server for `language` exited or failed to initialize; its documents
    /// are no longer tracked and must be re-opened once a server is back.
    ServerExited {
        language: String,
    },
    /// `window/showMessage`: kind 1=error, 2=warning, 3=info, 4=log.
    ShowMessage {
        kind: u32,
        message: String,
    },
    Error {
        method: String,
        message: String,
    },
    Log {
        message: String,
    },
    /// Emitted once after a language server's initialize handshake completes.
    ServerConnected {
        language: String,
        server_name: String,
    },
    /// Emitted when all $/progress indexing tokens for a server have finished.
    ServerReady {
        language: String,
    },
    /// A $/progress update from the server (begin, report, or end).
    Progress {
        language: String,
        report: ProgressReport,
    },
    #[cfg(feature = "plugins")]
    PluginResponse {
        token: u64,
        result: Result<Value, String>,
    },
    #[cfg(feature = "plugins")]
    ServerNotification {
        client: u64,
        method: String,
        params: Value,
    },
}

pub trait LspTarget {
    fn lsp_diagnostics_msg(
        &mut self,
        uri: &str,
        version: Option<i64>,
        diagnostics: &[protocol::LspDiagnostic],
    );
    fn lsp_goto_msg(&mut self, uri: &str, locations: &[protocol::LspLocation]);
    fn lsp_references_msg(&mut self, uri: &str, locations: &[protocol::LspLocation]);
    fn lsp_hover_msg(&mut self, uri: &str, contents: &str);
    fn handle_rename_result(&mut self, workspace_edit: &Value);
    fn handle_formatting_result(&mut self, uri: &str, edits: Vec<protocol::LspTextEdit>);
    fn lsp_code_action_msg(&mut self, uri: &str, actions: Vec<Value>);
    fn lsp_applied_edit(&mut self, edit: &Value);
    fn lsp_show_message(&mut self, kind: u32, message: &str);
    fn lsp_server_exited(&mut self, language: &str);
    fn lsp_action_resolved(&mut self, action: &Value);
    fn lsp_error_msg(&mut self, method: &str, message: &str);
    fn lsp_server_connected(&mut self, language: String, server_name: String);
    fn lsp_server_ready(&mut self, language: String);
    fn lsp_log_msg(&mut self, message: String);
    fn lsp_progress(&mut self, language: String, report: ProgressReport);
    #[cfg(feature = "plugins")]
    fn lsp_plugin_response(&mut self, token: u64, result: Result<Value, String>);
    #[cfg(feature = "plugins")]
    fn lsp_server_notification(&mut self, client: u64, method: String, params: Value);
}

impl LspMessage {
    pub(crate) fn apply(self, editor: &mut dyn crate::job_manager::JobTarget) {
        match self {
            Self::Diagnostics {
                uri,
                version,
                diagnostics,
            } => editor.lsp_diagnostics_msg(&uri, version, &diagnostics),
            Self::GotoDefinitionResult { locations, uri } => editor.lsp_goto_msg(&uri, &locations),
            Self::ReferencesResult { locations, uri } => {
                editor.lsp_references_msg(&uri, &locations);
            }
            Self::HoverResult { contents, uri } => editor.lsp_hover_msg(&uri, &contents),
            Self::RenameResult { workspace_edit } => editor.handle_rename_result(&workspace_edit),
            Self::FormattingResult { uri, edits } => editor.handle_formatting_result(&uri, edits),
            Self::CodeActionResult { actions, uri } => editor.lsp_code_action_msg(&uri, actions),
            Self::ApplyWorkspaceEdit { edit } => editor.lsp_applied_edit(&edit),
            Self::ShowMessage { kind, message } => editor.lsp_show_message(kind, &message),
            Self::ServerExited { language } => editor.lsp_server_exited(&language),
            Self::CodeActionResolved { action } => editor.lsp_action_resolved(&action),
            Self::Error { method, message } => editor.lsp_error_msg(&method, &message),
            Self::ServerConnected {
                language,
                server_name,
            } => editor.lsp_server_connected(language, server_name),
            Self::ServerReady { language } => editor.lsp_server_ready(language),
            Self::Log { message } => editor.lsp_log_msg(message),
            Self::Progress { language, report } => editor.lsp_progress(language, report),
            #[cfg(feature = "plugins")]
            Self::PluginResponse { token, result } => editor.lsp_plugin_response(token, result),
            #[cfg(feature = "plugins")]
            Self::ServerNotification {
                client,
                method,
                params,
            } => editor.lsp_server_notification(client, method, params),
        }
    }
}

/// Tracks per-document state sent to a language server.
#[derive(Debug)]
struct DocState {
    language: String,
    version: i64,
}

const POLL_LIMIT: usize = 16;
const POLL_BUDGET: Duration = Duration::from_millis(2);
const INDEXING_GRACE: Duration = Duration::from_millis(600);

/// The overall LSP integration layer. Owns one `LspClient` per active language server.
pub(crate) struct LspManager {
    /// language name -> active client
    clients: BTreeMap<String, LspClient>,
    /// Resume after this language, even if a single reply consumed the time budget.
    last_polled: String,
    /// normalized document URI -> `DocState`
    open_docs: HashMap<String, DocState>,
    /// project root, if any
    workspace_root: Option<PathBuf>,
    /// Plugin-registered server configs: language -> config
    registered_servers: HashMap<String, config::LspServerConfig>,
    /// language -> count of active $/progress tokens (indexing in progress when > 0)
    indexing_tokens: HashMap<String, usize>,
    /// language -> total begin events seen (for X/Y progress display)
    indexing_started: HashMap<String, usize>,
    /// language -> total end events seen
    indexing_ended: HashMap<String, usize>,
    /// language -> human-readable server name (e.g. "rust-analyzer"), set on initialize
    server_names: HashMap<String, String>,
    /// When `indexing_tokens` last dropped to 0. `ServerReady` fires after a 600ms
    /// grace period so rapid token bursts don't trigger premature readiness.
    indexing_idle_since: HashMap<String, std::time::Instant>,
    /// Documents queued for didOpen before their server's initialize handshake completes.
    /// language -> list of (uri, params) waiting to be sent.
    pending_opens: HashMap<String, Vec<(String, serde_json::Value)>>,
    /// Locally generated logs and any excess results from a single raw message.
    pending_messages: VecDeque<LspMessage>,
    /// language -> negotiated `Position.character` unit, from the server's
    /// initialize response (LSP defaults to UTF-16 when it omits the field).
    position_encodings: HashMap<String, crate::lsp::protocol::PositionEncoding>,
    /// language -> whether the server's initialize response negotiated
    /// incremental (as opposed to full-document) sync.
    incremental_sync: HashMap<String, bool>,
    /// language -> unexpected exits so far; respawning stops at `MAX_RESTARTS`
    /// (reset by `register_server`) so a crash-looping server can't spam.
    exits: HashMap<String, u32>,
    /// language -> active diagnostics-run progress tokens (never gate requests).
    flycheck_tokens: HashMap<String, std::collections::HashSet<String>>,
    /// Languages that reached `ServerReady` once; later progress only shows status.
    ready_once: std::collections::HashSet<String>,
    next_client_id: u64,
    #[cfg(feature = "plugins")]
    notification_subscriptions: std::collections::HashSet<String>,
    #[cfg(feature = "plugins")]
    orphaned_plugin_requests: VecDeque<u64>,
}

impl LspManager {
    /// True while `language`'s server is doing its initial load: requests
    /// would only queue behind it. Never true again once it has been ready.
    #[must_use]
    fn is_indexing(&self, language: &str) -> bool {
        if self.ready_once.contains(language) {
            return false;
        }
        if self.indexing_tokens.get(language).copied().unwrap_or(0) > 0 {
            return true;
        }
        self.indexing_idle_since.contains_key(language)
    }

    /// Returns true if the server for the given file path is still indexing.
    #[must_use]
    pub(crate) fn is_indexing_path(&self, path: &Path) -> bool {
        self.open_docs
            .get(&doc_key(path))
            .is_some_and(|s| self.is_indexing(&s.language))
    }
}

impl LspManager {
    #[must_use]
    pub(crate) fn new(workspace_root: Option<PathBuf>) -> Self {
        Self {
            clients: BTreeMap::new(),
            last_polled: String::new(),
            open_docs: HashMap::new(),

            workspace_root,
            registered_servers: HashMap::new(),
            indexing_tokens: HashMap::new(),
            indexing_started: HashMap::new(),
            indexing_ended: HashMap::new(),
            server_names: HashMap::new(),
            indexing_idle_since: HashMap::new(),
            pending_opens: HashMap::new(),
            pending_messages: VecDeque::new(),
            position_encodings: HashMap::new(),
            incremental_sync: HashMap::new(),
            exits: HashMap::new(),
            flycheck_tokens: HashMap::new(),
            ready_once: std::collections::HashSet::new(),
            next_client_id: 0,
            #[cfg(feature = "plugins")]
            notification_subscriptions: std::collections::HashSet::new(),
            #[cfg(feature = "plugins")]
            orphaned_plugin_requests: VecDeque::new(),
        }
    }

    /// Negotiated `Position.character` unit for the server handling `path`
    /// (UTF-16 if unknown/not yet negotiated, per the LSP default).
    #[must_use]
    pub(crate) fn position_encoding_for_path(
        &self,
        path: &Path,
    ) -> crate::lsp::protocol::PositionEncoding {
        self.position_encoding_for_uri(&path_to_uri(path))
    }

    /// Returns the negotiated position encoding for an already available URI.
    pub(crate) fn position_encoding_for_uri(
        &self,
        uri: &str,
    ) -> crate::lsp::protocol::PositionEncoding {
        self.open_docs
            .get(&normalize_uri(uri))
            .and_then(|s| self.position_encodings.get(&s.language))
            .copied()
            .unwrap_or_default()
    }

    /// Returns the LSP language name for a given document URI, if the document is open.
    #[must_use]
    pub(crate) fn language_for_uri(&self, uri: &str) -> Option<&str> {
        self.open_docs
            .get(&normalize_uri(uri))
            .map(|s| s.language.as_str())
    }

    /// Our current didChange version for an open document, so stale
    /// server snapshots (e.g. publishDiagnostics.version) can be detected.
    #[must_use]
    pub(crate) fn document_version(&self, uri: &str) -> Option<i64> {
        self.open_docs.get(&normalize_uri(uri)).map(|s| s.version)
    }

    /// Returns the human-readable server name for a language, if the server has connected.
    #[must_use]
    pub(crate) fn server_name(&self, lang: &str) -> Option<&str> {
        self.server_names.get(lang).map(std::string::String::as_str)
    }

    /// Returns (ended, started) for X/Y progress display, or None if no indexing has started.
    #[must_use]
    pub(crate) fn indexing_progress(&self, lang: &str) -> Option<(usize, usize)> {
        let started = self.indexing_started.get(lang).copied().unwrap_or(0);
        if started == 0 {
            return None;
        }
        let ended = self.indexing_ended.get(lang).copied().unwrap_or(0);
        Some((ended, started))
    }

    #[cfg(any(feature = "plugins", test))]
    /// Register a language server (called by plugins via `rift.lsp.register()`).
    pub(crate) fn register_server(&mut self, language: String, server: config::LspServerConfig) {
        self.exits.remove(&language);
        self.registered_servers.insert(language, server);
    }

    /// Whether `language`'s registered server declares `cap`. A server with
    /// no config on record is assumed to support everything.
    fn capability_allowed(&self, language: &str, cap: config::LspCapability) -> bool {
        self.registered_servers
            .get(language)
            .is_none_or(|c| c.has_capability(cap))
    }

    /// Walk up from `file` to find the nearest project root using the given markers.
    fn find_workspace_root(file: &Path, markers: &[String]) -> Option<PathBuf> {
        let mut dir = file.parent()?;
        loop {
            for marker in markers {
                if dir.join(marker).exists() {
                    return Some(dir.to_path_buf());
                }
            }
            dir = dir.parent()?;
        }
    }

    fn queue_log(&mut self, message: String) {
        self.pending_messages.push_back(LspMessage::Log { message });
    }

    /// Get or start the LSP client for a language (`None` if unregistered).
    /// `file_hint` locates the nearest project root for the initial `rootUri`.
    fn ensure_client(
        &mut self,
        language: &str,
        file_hint: Option<&Path>,
    ) -> Option<&mut LspClient> {
        if !self.clients.contains_key(language) {
            let server = self.registered_servers.get(language)?.clone();
            if self.exits.get(language).copied().unwrap_or(0) >= MAX_RESTARTS {
                self.queue_log(format!(
                    "LSP [{language}]: server exited {MAX_RESTARTS} times, not restarting"
                ));
                return None;
            }

            // Prefer the project root nearest to the opened file; fall back to
            // the global workspace root (cwd at launch).
            let root_uri = file_hint
                .and_then(|f| {
                    self.queue_log(format!("LSP [{}]: file_hint={}", language, f.display()));
                    Self::find_workspace_root(f, &server.root_markers)
                })
                .or_else(|| self.workspace_root.clone())
                .as_ref()
                .map(|p| protocol::path_to_uri(p));
            self.queue_log(format!(
                "LSP [{}]: rootUri={}",
                language,
                root_uri.as_deref().unwrap_or("null")
            ));

            // Keepalive: attach to a broker-owned warm server when possible,
            // so a fresh editor session skips the server's cold reindex.
            let keepalive = if server.keep_alive {
                LspClient::start_keepalive(&server.command, &server.args, root_uri.clone())
                    .map_err(|e| {
                        self.queue_log(format!(
                            "LSP [{language}]: keepalive unavailable ({e}), spawning directly"
                        ));
                    })
                    .ok()
            } else {
                None
            };
            let mut client = match keepalive {
                Some(c) => c,
                None => match LspClient::start(&server.command, &server.args, root_uri.clone()) {
                    Ok(c) => c,
                    Err(e) => {
                        self.queue_log(format!("LSP [{language}]: failed to start server ({e})"));
                        return None;
                    }
                },
            };
            self.next_client_id += 1;
            client.id = self.next_client_id;

            // Send initialize
            let params = initialize_params(root_uri, &server)?;

            client.send_request("initialize", params, None);

            self.clients.insert(language.to_string(), client);
        }

        self.clients.get_mut(language)
    }

    /// Notify the server that a document was opened. No-op (and untracked) when
    /// no server is registered, so a later call after registration can attach it.
    pub(crate) fn did_open(&mut self, path: &Path, language: &str, content: &str) {
        let uri = path_to_uri(path);
        let key = normalize_uri(&uri);

        if self.open_docs.contains_key(&key) {
            return;
        }

        // Ensure the client exists (spawns and sends initialize if needed).
        if self.ensure_client(language, Some(path)).is_none() {
            return;
        }

        self.open_docs.insert(
            key.clone(),
            DocState {
                language: language.to_string(),
                version: 1,
            },
        );

        let params = serde_json::to_value(DidOpenTextDocumentParams {
            text_document: TextDocumentItem {
                uri,
                language_id: config::language_id(language).to_string(),
                version: 1,
                text: content.to_string(),
            },
        })
        .unwrap_or(Value::Null);

        // Queue didOpen until the initialize handshake completes.
        // poll() flushes it once the client is ready.
        let initialized = self.clients.get(language).is_some_and(|c| c.initialized);
        if initialized {
            if let Some(client) = self.clients.get_mut(language) {
                client.send_notification("textDocument/didOpen", params);
            }
        } else {
            self.pending_opens
                .entry(language.to_string())
                .or_default()
                .push((key, params));
        }
    }

    #[cfg(test)]
    /// True when a `did_change` for `path` would actually reach a live client,
    /// so callers can skip materializing the document content otherwise.
    #[must_use]
    pub(crate) fn is_tracking(&self, path: &Path) -> bool {
        self.is_tracking_uri(&path_to_uri(path))
    }

    /// Reports whether an already normalized URI is tracked.
    pub(crate) fn is_tracking_uri(&self, uri: &str) -> bool {
        self.open_docs
            .get(&normalize_uri(uri))
            .is_some_and(|state| self.clients.contains_key(&state.language))
    }

    #[cfg(test)]
    /// Notify the server that a document's content changed.
    fn did_change(&mut self, path: &Path, content: &str) {
        self.did_change_uri(&path_to_uri(path), content);
    }

    /// Notify the server that a URI's content changed.
    pub(crate) fn did_change_uri(&mut self, uri: &str, content: &str) {
        let Some(state) = self.open_docs.get_mut(&normalize_uri(uri)) else {
            return;
        };
        state.version += 1;
        let (language, version) = (state.language.clone(), state.version);

        let Some(client) = self.clients.get_mut(&language) else {
            return;
        };

        let params = DidChangeTextDocumentParams {
            text_document: VersionedTextDocumentIdentifier {
                uri: uri.to_string(),
                version,
            },
            content_changes: vec![TextDocumentContentChangeEvent {
                range: None,
                text: content.to_string(),
            }],
        };

        client.send_notification_typed("textDocument/didChange", &params);
    }

    /// Send ordered incremental changes for a URI.
    pub(crate) fn did_change_incremental_uri(
        &mut self,
        uri: &str,
        changes: Vec<(LspRange, String)>,
    ) {
        let Some(state) = self.open_docs.get_mut(&normalize_uri(uri)) else {
            return;
        };
        state.version += 1;
        let (language, version) = (state.language.clone(), state.version);

        let Some(client) = self.clients.get_mut(&language) else {
            return;
        };

        let content_changes = changes
            .into_iter()
            .map(|(range, text)| TextDocumentContentChangeEvent {
                range: Some(range),
                text,
            })
            .collect();

        let params = DidChangeTextDocumentParams {
            text_document: VersionedTextDocumentIdentifier {
                uri: uri.to_string(),
                version,
            },
            content_changes,
        };

        client.send_notification_typed("textDocument/didChange", &params);
    }

    /// Reports whether the URI's server supports incremental synchronization.
    pub(crate) fn supports_incremental_sync_uri(&self, uri: &str) -> bool {
        self.open_docs
            .get(&normalize_uri(uri))
            .and_then(|s| self.incremental_sync.get(&s.language))
            .copied()
            .unwrap_or(false)
    }

    /// Notify the server that a document was saved.
    pub(crate) fn did_save(&mut self, path: &Path, content: Option<&str>) {
        let uri = path_to_uri(path);
        let Some(doc) = self.open_docs.get(&normalize_uri(&uri)) else {
            return;
        };
        let language = doc.language.clone();
        let Some(client) = self.clients.get_mut(&language) else {
            return;
        };

        let params = serde_json::to_value(DidSaveTextDocumentParams {
            text_document: TextDocumentIdentifier { uri },
            text: content.map(std::string::ToString::to_string),
        })
        .unwrap_or(Value::Null);

        client.send_notification("textDocument/didSave", params);
    }

    /// Notify the server that a document was closed.
    pub(crate) fn did_close(&mut self, path: &Path) {
        let uri = path_to_uri(path);
        let Some(state) = self.open_docs.remove(&normalize_uri(&uri)) else {
            return;
        };
        let Some(client) = self.clients.get_mut(&state.language) else {
            return;
        };

        let params = serde_json::to_value(DidCloseTextDocumentParams {
            text_document: TextDocumentIdentifier { uri },
        })
        .unwrap_or(Value::Null);

        client.send_notification("textDocument/didClose", params);
    }

    /// Resolve the client for `path`'s open document if it declares `cap`;
    /// returns the wire URI, its key, and the client.
    fn client_for_request(
        &mut self,
        path: &Path,
        cap: config::LspCapability,
    ) -> Option<(String, String, &mut LspClient)> {
        let uri = path_to_uri(path);
        let key = normalize_uri(&uri);
        let language = self.open_docs.get(&key)?.language.clone();
        if !self.capability_allowed(&language, cap) {
            return None;
        }
        let client = self.clients.get_mut(&language)?;
        Some((uri, key, client))
    }

    /// Send a position-based request (`method`) for the cursor at `line`/`col`.
    fn send_position_request<P: serde::Serialize>(
        &mut self,
        path: &Path,
        cap: config::LspCapability,
        method: &'static str,
        build: impl FnOnce(TextDocumentIdentifier) -> P,
    ) -> Option<u64> {
        let (uri, key, client) = self.client_for_request(path, cap)?;
        let params = serde_json::to_value(build(TextDocumentIdentifier { uri })).ok()?;
        Some(client.send_request(method, params, Some(key)))
    }

    /// Request goto definition. Returns the request id, or None if not available.
    pub(crate) fn goto_definition(&mut self, path: &Path, line: u32, col: u32) -> Option<u64> {
        self.send_position_request(
            path,
            config::LspCapability::GotoDefinition,
            "textDocument/definition",
            |text_document| TextDocumentPositionParams {
                text_document,
                position: LspPosition {
                    line,
                    character: col,
                },
            },
        )
    }

    /// Request references.
    pub(crate) fn references(&mut self, path: &Path, line: u32, col: u32) -> Option<u64> {
        self.send_position_request(
            path,
            config::LspCapability::References,
            "textDocument/references",
            |text_document| ReferenceParams {
                text_document,
                position: LspPosition {
                    line,
                    character: col,
                },
                context: ReferenceContext {
                    include_declaration: true,
                },
            },
        )
    }

    /// Request hover.
    pub(crate) fn hover(&mut self, path: &Path, line: u32, col: u32) -> Option<u64> {
        self.send_position_request(
            path,
            config::LspCapability::Hover,
            "textDocument/hover",
            |text_document| TextDocumentPositionParams {
                text_document,
                position: LspPosition {
                    line,
                    character: col,
                },
            },
        )
    }

    /// Request rename.
    pub(crate) fn rename(
        &mut self,
        path: &Path,
        line: u32,
        col: u32,
        new_name: String,
    ) -> Option<u64> {
        self.send_position_request(
            path,
            config::LspCapability::Rename,
            "textDocument/rename",
            |text_document| RenameParams {
                text_document,
                position: LspPosition {
                    line,
                    character: col,
                },
                new_name,
            },
        )
    }

    /// Request document formatting.
    pub(crate) fn format(
        &mut self,
        path: &Path,
        tab_size: u32,
        insert_spaces: bool,
    ) -> Option<u64> {
        self.send_position_request(
            path,
            config::LspCapability::Format,
            "textDocument/formatting",
            |text_document| DocumentFormattingParams {
                text_document,
                options: FormattingOptions {
                    tab_size,
                    insert_spaces,
                },
            },
        )
    }

    /// Request code actions at the cursor position, optionally scoped to specific diagnostics.
    pub(crate) fn code_action(
        &mut self,
        path: &Path,
        line: u32,
        col: u32,
        diagnostics: Vec<protocol::LspDiagnostic>,
    ) -> Option<u64> {
        self.send_position_request(
            path,
            config::LspCapability::CodeActions,
            "textDocument/codeAction",
            |text_document| CodeActionParams {
                text_document,
                range: LspRange {
                    start: LspPosition {
                        line,
                        character: col,
                    },
                    end: LspPosition {
                        line,
                        character: col + 1,
                    },
                },
                context: CodeActionContext {
                    diagnostics,
                    trigger_kind: 1,
                },
            },
        )
    }

    /// Resolve a code action that was returned without an edit field.
    /// The server fills in the `edit` field and returns the completed action.
    pub(crate) fn resolve_code_action(
        &mut self,
        language: &str,
        action: serde_json::Value,
    ) -> Option<u64> {
        let client = self.clients.get_mut(language)?;
        Some(client.send_request("codeAction/resolve", action, None))
    }

    pub(crate) fn register_wait<'a>(&'a self, wait: &mut crossbeam_channel::Select<'a>) {
        for client in self.clients.values() {
            wait.recv(&client.receiver);
        }
    }

    /// Local results have no receiver to wake the editor.
    pub(crate) fn has_pending_logs(&self) -> bool {
        #[cfg(feature = "plugins")]
        if !self.orphaned_plugin_requests.is_empty() {
            return true;
        }
        !self.pending_messages.is_empty()
    }

    pub(crate) fn next_deadline(&self) -> Option<Instant> {
        let deadlines = self
            .indexing_idle_since
            .values()
            .map(|t| *t + INDEXING_GRACE);
        #[cfg(feature = "plugins")]
        let deadlines = deadlines.chain(
            self.clients
                .values()
                .flat_map(|client| client.pending.values())
                .filter_map(|pending| pending.plugin?.deadline),
        );
        deadlines.min()
    }

    /// Poll one raw event per ready client in round-robin order. Unread events
    /// (including EOF) keep the editor's next wait ready.
    pub(crate) fn poll(&mut self) -> Vec<LspMessage> {
        if self.clients.is_empty()
            && self.indexing_idle_since.is_empty()
            && !self.has_pending_logs()
        {
            return Vec::new();
        }
        let start = Instant::now();
        let queued = self.pending_messages.len().min(POLL_LIMIT);
        let mut results: Vec<_> = self.pending_messages.drain(..queued).collect();
        if queued == POLL_LIMIT {
            return results;
        }

        let mut lang = std::mem::take(&mut self.last_polled);
        for _ in queued..POLL_LIMIT {
            let after = (Excluded(lang.as_str()), Unbounded);
            let through = (Unbounded, Included(lang.as_str()));
            let next = self
                .clients
                .range::<str, _>(after)
                .chain(self.clients.range::<str, _>(through))
                .find_map(|(key, client)| match client.receiver.try_recv() {
                    Ok(event) => Some((key, Some(event))),
                    Err(crossbeam_channel::TryRecvError::Disconnected) => Some((key, None)),
                    Err(crossbeam_channel::TryRecvError::Empty) => None,
                });
            let Some((key, event)) = next else {
                break;
            };
            if lang != *key {
                lang.clone_from(key);
            }
            if let Some((received, raw)) = event {
                if let Some(client) = self.clients.get_mut(&lang) {
                    client.processed_through = received;
                }
                self.route_raw(&lang, raw, &mut results);
            } else {
                results.push(self.server_exited(&lang));
            }
            if results.len() >= POLL_LIMIT || start.elapsed() >= POLL_BUDGET {
                break;
            }
        }
        self.last_polled = lang;

        let now = Instant::now();
        let ready = self.indexing_idle_since.extract_if(|lang, since| {
            let deadline = *since + INDEXING_GRACE;
            deadline <= now
                && self
                    .clients
                    .get(lang)
                    .is_none_or(|client| client.drained_through(deadline))
        });
        for (language, _) in ready.take(POLL_LIMIT) {
            self.ready_once.insert(language.clone());
            results.push(LspMessage::ServerReady { language });
        }

        #[cfg(feature = "plugins")]
        self.expire_plugin_requests(&mut results);

        // One notification can fan out to several editor messages. Deliver
        // overflow before polling another batch, without re-routing the event.
        if results.len() > POLL_LIMIT {
            self.pending_messages.extend(results.drain(POLL_LIMIT..));
        }
        results
    }

    fn route_raw(&mut self, lang: &str, raw: RawLspMessage, results: &mut Vec<LspMessage>) {
        match raw {
            RawLspMessage::Response { id, result } => {
                let pending = self
                    .clients
                    .get_mut(lang)
                    .and_then(|c| c.pending.remove(&id));
                #[cfg(feature = "plugins")]
                if let Some(token) = pending.as_ref().and_then(|p| p.plugin).map(|p| p.token) {
                    results.push(LspMessage::PluginResponse {
                        token,
                        result: Ok(result),
                    });
                    return;
                }
                let method = pending.as_ref().map_or("", |p| p.method.as_str());
                let uri = pending.as_ref().and_then(|p| p.uri.as_deref());
                if method == "initialize" {
                    self.handle_initialize_response(lang, &result, results);
                } else if method.is_empty() {
                } else if let Some(msg) = route_response(method, uri, result) {
                    results.push(msg);
                } else {
                    results.push(LspMessage::Log {
                        message: format!("LSP [{lang}]: unrouted response method='{method}'"),
                    });
                }
            }
            RawLspMessage::ResponseError { id, message } => {
                let pending = self
                    .clients
                    .get_mut(lang)
                    .and_then(|c| c.pending.remove(&id));
                #[cfg(feature = "plugins")]
                if let Some(token) = pending.as_ref().and_then(|p| p.plugin).map(|p| p.token) {
                    results.push(LspMessage::PluginResponse {
                        token,
                        result: Err(message),
                    });
                    return;
                }
                let method = pending.map_or_default(|p| p.method);
                let initialize_failed = method == "initialize";
                results.push(LspMessage::Error { method, message });
                if initialize_failed {
                    results.push(self.server_exited(lang));
                }
            }
            RawLspMessage::Notification { method, params } => {
                #[cfg(feature = "plugins")]
                self.forward_notification(lang, &method, &params, results);
                if method == "$/progress" {
                    self.on_progress(lang, &params, results);
                }
                if let Some(msg) = route_notification(&method, &params) {
                    results.push(msg);
                } else if method != "$/progress" {
                    results.push(LspMessage::Log {
                        message: format!(
                            "LSP [{lang}]: unhandled notification '{method}' params={params}"
                        ),
                    });
                }
            }
            RawLspMessage::ServerRequest { id, method, params } => {
                let response = self.server_request_response(lang, &method, &params, results);
                if let Some(c) = self.clients.get_mut(lang) {
                    c.send_response(id, response);
                }
            }
            RawLspMessage::ParseError { message } => {
                results.push(LspMessage::Log {
                    message: format!("LSP [{lang}]: {message}"),
                });
            }
        }
    }

    fn handle_initialize_response(
        &mut self,
        lang: &str,
        result: &Value,
        results: &mut Vec<LspMessage>,
    ) {
        results.push(LspMessage::Log {
            message: format!("LSP [{lang}]: initialize response received"),
        });
        if let Some(c) = self.clients.get_mut(lang) {
            c.initialized = true;
            c.send_notification("initialized", serde_json::json!({}));
        }

        // Server's chosen Position.character unit; LSP
        // defaults to UTF-16 when the field is absent.
        let encoding = result
            .get("capabilities")
            .and_then(|c| c.get("positionEncoding"))
            .and_then(|v| v.as_str())
            .and_then(crate::lsp::protocol::PositionEncoding::from_wire)
            .unwrap_or_default();
        self.position_encodings.insert(lang.to_string(), encoding);

        // textDocumentSync is either a bare number or an
        // object with a `change` field; 2 == Incremental.
        let sync = result
            .get("capabilities")
            .and_then(|c| c.get("textDocumentSync"));
        let sync_kind = sync.and_then(serde_json::Value::as_u64).or_else(|| {
            sync.and_then(|s| s.get("change"))
                .and_then(serde_json::Value::as_u64)
        });
        self.incremental_sync
            .insert(lang.to_string(), sync_kind == Some(2));

        // Flush any didOpen calls that arrived before initialization.
        let queued = self.pending_opens.remove(lang).unwrap_or_default();
        results.push(LspMessage::Log {
            message: format!(
                "LSP [{}]: flushing {} queued didOpen(s)",
                lang,
                queued.len()
            ),
        });
        for (uri, params) in queued {
            results.push(LspMessage::Log {
                message: format!("LSP [{lang}]: didOpen -> {uri}"),
            });
            if let Some(c) = self.clients.get_mut(lang) {
                c.send_notification("textDocument/didOpen", params);
            }
        }

        // Extract the human-readable server name from capabilities,
        // falling back to the language name if the server omits it.
        let server_name = result
            .get("serverInfo")
            .and_then(|si| si.get("name"))
            .and_then(|n| n.as_str())
            .unwrap_or(lang)
            .to_string();
        self.server_names
            .insert(lang.to_string(), server_name.clone());
        results.push(LspMessage::ServerConnected {
            language: lang.to_string(),
            server_name,
        });
        // Seed the idle timer so ServerReady fires if no $/progress tokens arrive.
        self.indexing_idle_since
            .entry(lang.to_string())
            .or_insert_with(std::time::Instant::now);
    }

    fn server_request_response(
        &self,
        lang: &str,
        method: &str,
        params: &Value,
        results: &mut Vec<LspMessage>,
    ) -> Value {
        match method {
            // One null per requested item; a bare null is a protocol error.
            "workspace/configuration" => {
                let n = params
                    .get("items")
                    .and_then(|i| i.as_array())
                    .map_or(0, std::vec::Vec::len);
                Value::Array(vec![Value::Null; n])
            }
            "workspace/applyEdit" => {
                if let Some(edit) = params.get("edit").cloned() {
                    results.push(LspMessage::ApplyWorkspaceEdit { edit });
                }
                serde_json::json!({ "applied": true })
            }
            "workspace/workspaceFolders" => self
                .clients
                .get(lang)
                .and_then(|c| c.root_uri.clone())
                .map_or(Value::Null, |uri| {
                    let name = uri.rsplit('/').next().unwrap_or("workspace");
                    serde_json::json!([{ "uri": uri, "name": name }])
                }),
            _ => Value::Null,
        }
    }

    #[cfg(test)]
    /// Returns `true` if there is an active LSP client for the given file path.
    #[must_use]
    fn has_client_for_path(&self, path: &Path) -> bool {
        self.open_docs.contains_key(&doc_key(path))
    }

    /// Track a `$/progress` token; `ServerReady` fires once every gating token has
    /// ended. Flycheck runs never gate or surface a Progress message, so they can't clobber the status bar with stale indexing counts.
    fn on_progress(&mut self, lang: &str, params: &Value, results: &mut Vec<LspMessage>) {
        let val = params.get("value").cloned().unwrap_or(Value::Null);
        let kind = val.get("kind").and_then(|k| k.as_str()).unwrap_or("");
        let title = val.get("title").and_then(|t| t.as_str()).unwrap_or("");
        let token = params
            .get("token")
            .map_or_default(std::string::ToString::to_string);
        let report = ProgressReport::from_value(&token, &val);

        let flychecks = self.flycheck_tokens.entry(lang.to_string()).or_default();
        let counter = self.indexing_tokens.entry(lang.to_string()).or_insert(0);
        match kind {
            "begin" => {
                if is_flycheck_progress(&token, title) {
                    flychecks.insert(token);
                    return;
                }
                *counter += 1;
                // Cancel any pending idle timer: a new token arrived.
                self.indexing_idle_since.remove(lang);
                *self.indexing_started.entry(lang.to_string()).or_insert(0) += 1;
                results.push(LspMessage::Progress {
                    language: lang.to_string(),
                    report,
                });
            }
            "report" => {
                if flychecks.contains(&token) {
                    return;
                }
                results.push(LspMessage::Progress {
                    language: lang.to_string(),
                    report,
                });
            }
            "end" => {
                if flychecks.remove(&token) {
                    return;
                }
                *counter = counter.saturating_sub(1);
                *self.indexing_ended.entry(lang.to_string()).or_insert(0) += 1;
                results.push(LspMessage::Progress {
                    language: lang.to_string(),
                    report,
                });
                // Start the idle timer: ServerReady fires after 600ms
                // of no new begin events, guarding against token bursts.
                if *counter == 0 {
                    self.indexing_idle_since
                        .entry(lang.to_string())
                        .or_insert_with(std::time::Instant::now);
                }
            }
            _ => {}
        }
    }

    fn server_exited(&mut self, language: &str) -> LspMessage {
        self.forget_server(language);
        *self.exits.entry(language.to_owned()).or_insert(0) += 1;
        LspMessage::ServerExited {
            language: language.to_owned(),
        }
    }

    /// Drop every trace of `language`'s server: the client (killing an owned
    /// process), its documents, and its readiness/progress bookkeeping.
    fn forget_server(&mut self, language: &str) {
        #[cfg(feature = "plugins")]
        self.orphan_plugin_requests(language);
        self.clients.remove(language);
        self.open_docs.retain(|_, s| s.language != language);
        self.pending_opens.remove(language);
        self.indexing_tokens.remove(language);
        self.indexing_started.remove(language);
        self.indexing_ended.remove(language);
        self.indexing_idle_since.remove(language);
        self.server_names.remove(language);
        self.position_encodings.remove(language);
        self.incremental_sync.remove(language);
        self.flycheck_tokens.remove(language);
        self.ready_once.remove(language);
    }

    #[cfg(test)]
    pub(crate) fn shutdown_all(&mut self) {
        for client in self.clients.values_mut() {
            let _ = client.send_request("shutdown", Value::Null, None);
        }
        for client in self.clients.values_mut() {
            client.send_notification("exit", Value::Null);
        }
        // Brief grace period for servers to exit on `exit`; dropping each
        // client below kills+reaps anything still running.
        std::thread::sleep(std::time::Duration::from_millis(200));
        self.clients.clear();
    }
}

fn initialize_params(root_uri: Option<String>, server: &config::LspServerConfig) -> Option<Value> {
    let workspace_folders = root_uri.as_ref().map(|uri| {
        let name = uri.rsplit('/').next().unwrap_or("workspace").to_string();
        vec![protocol::WorkspaceFolder {
            uri: uri.clone(),
            name,
        }]
    });
    serde_json::to_value(InitializeParams {
        process_id: Some(std::process::id()),
        root_uri,
        workspace_folders,
        capabilities: ClientCapabilities {
            general: GeneralCapabilities {
                position_encodings: vec!["utf-16".into(), "utf-8".into()],
            },
            text_document: TextDocumentClientCapabilities {
                synchronization: TextDocumentSyncClientCapabilities {
                    dynamic_registration: false,
                    will_save: false,
                    did_save: true,
                },
                hover: protocol::HoverClientCapabilities::default(),
                definition: protocol::DefinitionClientCapabilities::default(),
                references: protocol::ReferencesClientCapabilities::default(),
                rename: protocol::RenameClientCapabilities::default(),
                formatting: protocol::FormattingClientCapabilities::default(),
                publish_diagnostics: protocol::PublishDiagnosticsClientCapabilities::default(),
                code_action: protocol::CodeActionClientCapabilities::default(),
            },
            workspace: protocol::WorkspaceClientCapabilities {
                apply_edit: true,
                workspace_edit: protocol::WorkspaceEditClientCapabilities {
                    document_changes: true,
                },
            },
            window: WindowCapabilities {
                work_done_progress: true,
            },
        },
        initialization_options: server.initialization_options.clone(),
    })
    .ok()
}

/// Map key for a document path: its normalized URI.
fn doc_key(path: &Path) -> String {
    normalize_uri(&path_to_uri(path))
}

/// Unexpected server exits tolerated per language before we stop respawning.
const MAX_RESTARTS: u32 = 3;

/// A diagnostics run (rust-analyzer flycheck, `cargo check/clippy`, ...):
/// the server answers requests while it runs, so it must not gate them.
fn is_flycheck_progress(token: &str, title: &str) -> bool {
    let token = token.to_ascii_lowercase();
    let title = title.to_ascii_lowercase();
    token.contains("flycheck")
        || title.contains("check")
        || title.contains("clippy")
        || title.contains("diagnostic")
        || title.contains("lint")
}

fn route_response(method: &str, uri: Option<&str>, result: Value) -> Option<LspMessage> {
    let uri = uri.unwrap_or("").to_string();
    match method {
        "textDocument/definition" | "textDocument/declaration" | "textDocument/typeDefinition" => {
            let locations = parse_locations(result);
            Some(LspMessage::GotoDefinitionResult { locations, uri })
        }
        "textDocument/references" => {
            let locations = parse_locations(result);
            Some(LspMessage::ReferencesResult { locations, uri })
        }
        "textDocument/hover" => {
            let contents = extract_hover_text(&result).unwrap_or_default();
            Some(LspMessage::HoverResult { contents, uri })
        }
        "textDocument/rename" => Some(LspMessage::RenameResult {
            workspace_edit: result,
        }),
        "textDocument/formatting" => {
            let edits = parse_text_edits(result);
            Some(LspMessage::FormattingResult { uri, edits })
        }
        "textDocument/codeAction" => {
            let actions = parse_code_actions(result);
            Some(LspMessage::CodeActionResult { actions, uri })
        }
        "codeAction/resolve" => Some(LspMessage::CodeActionResolved { action: result }),
        // "initialize" is answered by the caller, which sends the initialized notification.
        _ => None,
    }
}

fn route_notification(method: &str, params: &Value) -> Option<LspMessage> {
    match method {
        "textDocument/publishDiagnostics" => {
            let uri = params["uri"].as_str()?.to_string();
            let version = params.get("version").and_then(serde_json::Value::as_i64);
            let diags: Vec<protocol::LspDiagnostic> =
                params["diagnostics"].as_array().map_or_default(|arr| {
                    arr.iter()
                        .filter_map(|v| serde_json::from_value(v.clone()).ok())
                        .collect()
                });
            Some(LspMessage::Diagnostics {
                uri,
                version,
                diagnostics: diags,
            })
        }
        "window/showMessage" => Some(LspMessage::ShowMessage {
            kind: u32::try_from(params["type"].as_u64().unwrap_or(3)).unwrap_or(3),
            message: params["message"].as_str()?.to_string(),
        }),
        "window/logMessage" => Some(LspMessage::Log {
            message: params["message"].as_str()?.to_string(),
        }),
        _ => None,
    }
}

/// `Location | Location[] | LocationLink[] | null`.
fn parse_locations(result: Value) -> Vec<protocol::LspLocation> {
    match result {
        Value::Array(arr) => arr
            .into_iter()
            .filter_map(protocol::location_from_value)
            .collect(),
        Value::Object(_) => protocol::location_from_value(result).into_iter().collect(),
        _ => vec![],
    }
}

fn extract_hover_text(result: &Value) -> Option<String> {
    if result.is_null() {
        return None;
    }
    let contents = &result["contents"];
    // contents can be: string, MarkedString, { kind, value }, or array of those
    if let Some(s) = contents.as_str() {
        return Some(s.to_string());
    }
    if let Some(v) = contents.get("value").and_then(|v| v.as_str()) {
        return Some(v.to_string());
    }
    if let Some(arr) = contents.as_array() {
        let parts: Vec<String> = arr
            .iter()
            .filter_map(|item| {
                item.as_str()
                    .map(std::string::ToString::to_string)
                    .or_else(|| {
                        item.get("value")
                            .and_then(|v| v.as_str())
                            .map(std::string::ToString::to_string)
                    })
            })
            .collect();
        if !parts.is_empty() {
            return Some(parts.join("\n\n"));
        }
    }
    None
}

fn parse_text_edits(result: Value) -> Vec<protocol::LspTextEdit> {
    match result {
        Value::Array(arr) => arr
            .into_iter()
            .filter_map(|v| serde_json::from_value(v).ok())
            .collect(),
        _ => vec![],
    }
}

fn parse_code_actions(result: Value) -> Vec<Value> {
    match result {
        Value::Array(arr) => arr
            .into_iter()
            .filter(|v| v.get("title").is_some())
            .collect(),
        _ => vec![],
    }
}

#[cfg(test)]
#[path = "mod_fns.rs"]
mod mod_fns;

#[cfg(test)]
mod annotation_tests;
#[cfg(all(test, feature = "plugins"))]
mod plugin_api_tests;
#[cfg(test)]
mod tests;
// Re-export LspMessage for test access
