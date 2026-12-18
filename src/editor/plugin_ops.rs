use super::Editor;
use crate::command_line::settings::resolver::OptionScope;
use crate::document::ops::BufferTarget;
use crate::document::DocumentId;
use crate::plugin::lua_host::{
    BufAnnotations, BufEntry, BufMeta, BufUpdate, HistoryAvailability, SyncKeys,
};
use crate::plugin::{AnnotationSpec, BufSyncKey, PluginGeneration, PluginMutation};
use crate::term::TerminalBackend;
use std::hash::{Hash, Hasher};

#[derive(Hash)]
struct LuaBufView<'a> {
    id: u64,
    name: std::borrow::Cow<'a, str>,
    is_current: bool,
    path: Option<&'a std::path::Path>,
    is_read_only: bool,
}

impl From<LuaBufView<'_>> for BufEntry {
    fn from(view: LuaBufView<'_>) -> Self {
        Self {
            id: usize::try_from(view.id).unwrap_or(usize::MAX),
            name: view.name.into_owned(),
            is_current: view.is_current,
            path: view.path.map(|p| p.to_string_lossy().into_owned()),
            is_read_only: view.is_read_only,
        }
    }
}

const fn lua_kind(kind: crate::wrap::RangeKind) -> &'static str {
    match kind {
        crate::wrap::RangeKind::Charwise => "char",
        crate::wrap::RangeKind::Linewise => "line",
        crate::wrap::RangeKind::Blockwise => "block",
    }
}

fn fingerprint<I: Hash>(items: impl IntoIterator<Item = I>) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for item in items {
        item.hash(&mut hasher);
    }
    hasher.finish()
}

fn lua_buf_cursor(doc: &crate::document::Document) -> (usize, usize) {
    let cursor = doc.buffer().cursor();
    let row = doc.buffer().line_index.get_line_at(cursor);
    let col = cursor.saturating_sub(doc.buffer().line_index.get_line_start(row));
    (row, col)
}

fn lua_buf_sync_key(
    doc: &crate::document::Document,
    selection: &[crate::selection::Region],
) -> BufSyncKey {
    BufSyncKey {
        text: doc.buffer().revision(),
        text_held: true,
        meta: fingerprint([(
            lua_buf_cursor(doc),
            doc.kind.kind_str(),
            doc.syntax.as_ref().map(|s| s.language_name.as_str()),
            doc.path().map(std::path::Path::as_os_str),
            doc.history.can_undo(),
            doc.history.can_redo(),
            doc.is_dirty(),
            doc.edit_policy(),
        )]),
        options: doc.options().revision(),
        annotations: doc.annotations.revision(),
        selection: fingerprint(selection.iter().map(|r| (r.anchor, r.cursor, r.kind as u8))),
    }
}

fn lua_buf_meta(doc: &crate::document::Document) -> BufMeta {
    BufMeta {
        kind: doc.kind.kind_str().to_string(),
        cursor: lua_buf_cursor(doc),
        filetype: doc.syntax.as_ref().map(|s| s.language_name.clone()),
        file_path: doc.path().map(|p| p.to_string_lossy().into_owned()),
        history: HistoryAvailability {
            can_undo: doc.history.can_undo(),
            can_redo: doc.history.can_redo(),
        },
        is_dirty: doc.is_dirty(),
        edit_policy: doc.edit_policy(),
    }
}

fn lua_annotations(doc: &crate::document::Document) -> BufAnnotations {
    use crate::annotations::{Anchor, AnnotationOwner};
    use crate::plugin::lua_host::AnnotationView;
    let views = doc
        .annotations
        .iter()
        .map(|a| {
            let (anchor, start, end) = match a.anchor {
                Anchor::Point(p) => ("point", p.offset, p.offset),
                Anchor::Range(s, e) => ("range", s.offset, e.offset),
                Anchor::Line(l) => ("line", l, l),
            };
            AnnotationView {
                id: a.id.get(),
                kind: a.kind.as_arc(),
                owner: a.owner.as_str(),
                plugin: match &a.owner {
                    AnnotationOwner::Plugin(name) if !name.starts_with("hl:") => {
                        Some(std::sync::Arc::clone(name))
                    }
                    _ => None,
                },
                namespace: a.namespace.clone(),
                anchor,
                start,
                end,
                payload: a.payload.clone(),
                visible: a.visible,
                interactive: a.is_interactive(),
            }
        })
        .collect();
    BufAnnotations {
        views,
        next_id: doc.annotations.peek_next_id().get(),
    }
}

fn lua_buf_update(
    doc: &crate::document::Document,
    key: BufSyncKey,
    previous: Option<BufSyncKey>,
    selection: Vec<crate::selection::Region>,
) -> BufUpdate {
    let changed = |part: fn(&BufSyncKey) -> u64| {
        previous.is_none_or(|previous| part(&previous) != part(&key))
    };
    let location_list_updated = changed(|k| k.text) || changed(|k| k.meta);
    BufUpdate {
        text: (changed(|k| k.text) || changed(|k| u64::from(k.text_held)))
            .then(|| doc.buffer().clone()),
        meta: changed(|k| k.meta).then(|| lua_buf_meta(doc)),
        options: changed(|k| k.options).then(|| (**doc.options()).clone()),
        annotations: changed(|k| k.annotations).then(|| lua_annotations(doc)),
        selection: changed(|k| k.selection).then_some(selection),
        location_list: if location_list_updated && doc.kind.kind_str() == "location_list" {
            doc.location_list_entries().ok().map(<[_]>::to_vec)
        } else {
            None
        },
        location_list_updated,
    }
}

pub(super) fn lua_buf_selection(
    doc: &crate::document::Document,
    visual: Option<crate::wrap::RangeKind>,
    focused: bool,
) -> Vec<crate::selection::Region> {
    let Some(kind) = visual else {
        return Vec::new();
    };
    let mut regions = doc.selections().regions.clone();
    if focused {
        regions.extend(doc.visual_region(kind));
    }
    regions
}

const PLUGIN_MUTATION_ROUNDS: usize = 16;

impl<T: TerminalBackend> Editor<T> {
    pub(super) fn call_plugins<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        self.update_lua_state();
        let result = f(self);
        self.apply_plugin_mutations();
        if self.plugin_mutation_rounds.is_none() {
            self.plugin_host.release_lua_text();
        }
        result
    }

    pub(super) fn update_lua_state(&self) {
        if !self.plugin_host.lua_state_wanted() {
            return;
        }
        crate::perf_span!("lua_state_sync", crate::perf::PerfFields::default());
        self.plugin_host.invalidate_diverged_lua_buffers();

        let synced = self.plugin_host.lua_synced_keys();
        let keys = self.lua_sync_keys();
        let mode = self.current_mode.as_str();
        let buf_id = usize::try_from(self.active_document_id().get()).unwrap_or(usize::MAX);
        let creation_ids =
            self.refill_plugin_creation_ids(self.plugin_host.lua_take_creation_ids());
        let bufs = self.lua_buf_snapshots();

        let window_size = (
            u16::try_from(self.render_system.compositor.rows()).unwrap_or(u16::MAX),
            u16::try_from(self.render_system.compositor.cols()).unwrap_or(u16::MAX),
        );
        let scroll = self.focused_viewport().scroll_position();
        let scroll = (scroll.top_line, scroll.left_col);
        let focused_win_id = self.split_tree.focused_window_id().get();
        let taken_window_ids = self.plugin_host.lua_take_window_ids();
        let win_ids = self.split_tree.refill_plugin_ids(&taken_window_ids);
        let previous_win_id = self
            .split_tree
            .previous_window()
            .map(super::super::split::window::WindowId::get);
        let buf_list = (keys.buf_list != synced.buf_list)
            .then(|| self.lua_buf_views().map(BufEntry::from).collect());
        let win_list = (keys.win_list != synced.win_list).then(|| self.lua_win_list());
        let win_layout = (keys.win_list != synced.win_list).then(|| self.split_tree.root().clone());
        #[cfg(feature = "lsp")]
        let lsp_diagnostics =
            (keys.lsp_diagnostics != synced.lsp_diagnostics).then(|| self.lua_lsp_diagnostics());
        #[cfg(not(feature = "lsp"))]
        let lsp_diagnostics = None;
        #[cfg(feature = "lsp")]
        let lsp_clients = (keys.lsp_clients != synced.lsp_clients).then(|| self.lua_lsp_clients());
        #[cfg(not(feature = "lsp"))]
        let lsp_clients = None;
        let buffer_vars = (keys.buffer_vars != synced.buffer_vars).then(|| self.lua_buffer_vars());
        let user_settings =
            (keys.user_settings != synced.user_settings).then(|| self.state.settings.clone());
        let clipboard_ring =
            (keys.clipboard_ring != synced.clipboard_ring).then(|| self.lua_clipboard_ring());
        let registers = (keys.registers != synced.registers).then(|| self.lua_registers());
        #[cfg(feature = "terminal_emulation")]
        let terminals = (keys.terminals != synced.terminals).then(|| self.lua_terminals());
        #[cfg(feature = "treesitter")]
        let syntax = self.lua_syntax_snapshots();

        self.plugin_host
            .lua_update_state(crate::plugin::lua_host::StateUpdate {
                buf_id,
                bufs,
                creation_ids,
                mode,
                window_size,
                search_pattern: self.state.last_search_query.clone(),
                scroll,
                focused_win_id,
                win_ids,
                previous_win_id,
                keys,
                buf_list,
                win_list,
                win_layout,
                lsp_diagnostics,
                lsp_clients,
                buffer_vars,
                user_settings,
                clipboard_ring,
                registers,
                #[cfg(feature = "terminal_emulation")]
                terminals,
                #[cfg(feature = "treesitter")]
                syntax,
            });
    }

    fn lua_clipboard_ring(&self) -> Vec<crate::plugin::lua_host::RingEntry> {
        self.clipboard_ring
            .entries()
            .iter()
            .map(|clip| (clip.to_text(), lua_kind(clip.kind())))
            .collect()
    }

    fn lua_registers(&self) -> Vec<crate::plugin::lua_host::RegisterEntry> {
        self.registers
            .named
            .iter()
            .map(|(name, clip)| (name, clip.to_text(), lua_kind(clip.kind())))
            .chain(
                self.text_registers()
                    .map(|(name, text)| (name, text.to_owned(), "char")),
            )
            .collect()
    }

    fn lua_sync_keys(&self) -> SyncKeys {
        let mut layout = std::collections::hash_map::DefaultHasher::new();
        (
            self.render_system.compositor.rows(),
            self.render_system.compositor.cols(),
        )
            .hash(&mut layout);
        self.split_tree.hash_layout(&mut layout);
        self.state.settings.revision().hash(&mut layout);
        for (id, window) in self.split_tree.windows() {
            self.window_view(*id)
                .map(|view| {
                    (
                        view.top_line(),
                        view.top_visual_row(),
                        view.left_col(),
                        view.visible_rows(),
                    )
                })
                .hash(&mut layout);
            window.options.hash(&mut layout);
            self.document_manager
                .get_document(window.document_id)
                .map(|doc| {
                    (
                        window.view_cursor(doc.buffer()),
                        doc.buffer().revision(),
                        doc.options().revision(),
                        doc.annotations.revision(),
                    )
                })
                .hash(&mut layout);
        }
        SyncKeys {
            user_settings: Some(self.state.settings.revision()),
            clipboard_ring: Some(self.clipboard_ring.revision()),
            registers: Some(self.registers.revision),
            #[cfg(feature = "terminal_emulation")]
            terminals: Some(fingerprint(
                self.document_manager
                    .documents_iter()
                    .filter(|doc| doc.is_terminal())
                    .map(|doc| doc.id.get()),
            )),
            buf_list: Some(fingerprint(self.lua_buf_views())),
            win_list: Some(layout.finish()),
            #[cfg(feature = "lsp")]
            lsp_diagnostics: Some(fingerprint(
                std::iter::once((self.lsp_diagnostics.revision(), None)).chain(
                    self.document_manager
                        .documents_iter()
                        .map(|doc| (doc.id.get(), doc.path())),
                ),
            )),
            #[cfg(not(feature = "lsp"))]
            lsp_diagnostics: None,
            #[cfg(feature = "lsp")]
            lsp_clients: Some(fingerprint(self.lua_lsp_clients())),
            #[cfg(not(feature = "lsp"))]
            lsp_clients: None,
            buffer_vars: Some(fingerprint(
                self.document_manager
                    .documents_iter()
                    .map(|doc| (doc.id.get(), doc.vars().revision())),
            )),
        }
    }

    #[cfg(feature = "treesitter")]
    fn lua_syntax_snapshots(
        &self,
    ) -> Option<Vec<(u64, Option<crate::syntax::snapshot::BufferSyntax>)>> {
        let parsed = || {
            self.document_manager.documents_iter().filter_map(|doc| {
                let syntax = doc.syntax.as_ref()?;
                let root_id = syntax.tree.as_ref()?.root_node().id();
                Some((doc, syntax, root_id))
            })
        };
        if self.plugin_host.syntax_unchanged(
            parsed().map(|(doc, _, root_id)| (doc.id.get(), doc.buffer().revision(), root_id)),
        ) {
            return None;
        }
        let synced: Vec<(u64, Option<crate::syntax::snapshot::BufferSyntax>)> = parsed()
            .map(|(doc, syntax, root_id)| {
                let id = doc.id.get();
                let fresh = self
                    .plugin_host
                    .syntax_needs_sync(id, doc.buffer().revision(), root_id)
                    .then(|| syntax.snapshot(id, doc.buffer()))
                    .flatten();
                (id, fresh)
            })
            .collect();
        let live: Vec<u64> = synced.iter().map(|(id, _)| *id).collect();
        self.plugin_host.retain_synced_syntax(&live);
        Some(synced)
    }

    pub(super) fn lua_buf_snapshots(&self) -> Option<Vec<(u64, BufUpdate)>> {
        let visual = self.current_mode.visual_range_kind();
        let focused = self.active_document_id();
        let keyed = || {
            self.document_manager.documents_iter().map(|doc| {
                let selection = lua_buf_selection(doc, visual, doc.id == focused);
                (doc, lua_buf_sync_key(doc, &selection), selection)
            })
        };
        if self
            .plugin_host
            .bufs_unchanged(keyed().map(|(doc, key, _)| (doc.id.get(), key)))
        {
            return None;
        }
        let updates: Vec<(u64, BufUpdate)> = keyed()
            .map(|(doc, key, selection)| {
                let id = doc.id.get();
                let previous = self.plugin_host.sync_buf(id, key);
                (id, lua_buf_update(doc, key, previous, selection))
            })
            .collect();
        let live: Vec<u64> = updates.iter().map(|(id, _)| *id).collect();
        self.plugin_host.retain_synced_bufs(&live);
        Some(updates)
    }

    fn lua_buf_views(&self) -> impl Iterator<Item = LuaBufView<'_>> {
        let active = self.active_document_id();
        self.document_manager.tabs().map(move |doc| LuaBufView {
            id: doc.id.get(),
            name: doc.display_name(),
            is_current: doc.id == active,
            path: doc.path(),
            is_read_only: doc.is_read_only(),
        })
    }

    fn lua_win_list(&self) -> Vec<crate::plugin::lua_host::WinEntry> {
        let total_rows = self.render_system.compositor.rows();
        let total_cols = self.render_system.compositor.cols();
        let win_layouts = self.split_tree.compute_layout(total_rows, total_cols);
        win_layouts
            .iter()
            .map(|l| {
                let buf = self.split_tree.get_window(l.window_id).map_or(0, |w| {
                    usize::try_from(w.document_id.get()).unwrap_or(usize::MAX)
                });
                let (top, left, visible_rows) =
                    self.window_view(l.window_id).map_or((0, 0, 0), |view| {
                        (view.top_line(), view.left_col(), view.visible_rows())
                    });
                let cursor = self
                    .split_tree
                    .get_window(l.window_id)
                    .and_then(|window| {
                        self.document_manager
                            .get_document(window.document_id)
                            .map(|doc| window.view_cursor(doc.buffer()))
                    })
                    .unwrap_or(0);
                let view = self.window_view(l.window_id);
                let top_visual = view.map_or(0, crate::viewport::Viewport::top_visual_row);
                let window = self.split_tree.get_window(l.window_id);
                let doc = window
                    .and_then(|window| self.document_manager.get_document(window.document_id));
                let wrap_supported = doc.is_some_and(|doc| {
                    doc.projection() == crate::document::runtime::TextProjectionPolicy::PlainText
                });
                let trailing = |include_lsp: bool| -> Vec<usize> {
                    doc.filter(|_| wrap_supported).map_or_else(Vec::new, |doc| {
                        doc.annotations
                            .trailing_adornment_lines(include_lsp, |byte| {
                                doc.buffer()
                                    .line_index
                                    .get_line_at(doc.buffer().byte_to_char(byte))
                            })
                    })
                };
                let visible_cols = view.map_or(l.cols, crate::viewport::Viewport::visible_cols);
                let leading: Vec<_> = doc.map_or_else(Vec::new, |doc| {
                    doc.annotations
                        .inline_adornments(None, None, 0..doc.buffer().byte_len().saturating_add(1))
                        .into_iter()
                        .filter_map(|(start, _, text, _, leading)| {
                            leading.then(|| (start, text.chars().count()))
                        })
                        .collect()
                });
                crate::plugin::lua_host::WinEntry {
                    id: l.window_id.get(),
                    buf,
                    row: l.row,
                    col: l.col,
                    rows: l.rows,
                    cols: l.cols,
                    top,
                    left,
                    visible_rows,
                    cursor,
                    follows_buffer: window
                        .is_none_or(crate::split::window::Window::follows_buffer_cursor),
                    top_visual,
                    wrap_supported,
                    eol_rows: trailing(true).into(),
                    non_lsp_eol_rows: trailing(false).into(),
                    visible_cols,
                    leading: leading.into(),
                    options: window.map_or_default(|window| window.options.clone()),
                }
            })
            .collect()
    }

    #[cfg(feature = "lsp")]
    fn lua_lsp_diagnostics(&self) -> crate::plugin::lua_host::LspDiagnosticsSnapshot {
        self.lsp_diagnostics
            .iter()
            .map(|(uri, diags)| {
                let doc = crate::lsp::protocol::uri_to_path(uri)
                    .and_then(|p| self.document_manager.find_open_document_id(&p))
                    .and_then(|id| self.document_manager.get_document(id));
                let encoding = self.lsp_manager.position_encoding_for_uri(uri);
                let entries = diags
                    .iter()
                    .map(|d| {
                        let line = d.range.start.line;
                        let col = doc.map_or(d.range.start.character, |doc| {
                            let row = line as usize;
                            let char_col =
                                doc.lsp_char_offset_in_line(row, d.range.start.character, encoding);
                            u32::try_from(doc.buffer().char_col_to_byte_col(row, char_col))
                                .unwrap_or(u32::MAX)
                        });
                        (line, col, d.severity.unwrap_or(1), d.message.clone())
                    })
                    .collect();
                (uri.clone(), entries)
            })
            .collect()
    }

    #[cfg(feature = "terminal_emulation")]
    fn lua_terminals(&self) -> Vec<(u64, crate::term::terminal::TerminalLive)> {
        self.document_manager
            .documents_iter()
            .filter_map(|doc| Some((doc.id.get(), doc.terminal_live()?)))
            .collect()
    }

    fn lua_buffer_vars(
        &self,
    ) -> std::collections::HashMap<
        u64,
        std::collections::HashMap<String, crate::annotations::value::Value>,
    > {
        self.document_manager
            .documents_iter()
            .map(|doc| (doc.id.get(), (**doc.vars()).clone()))
            .collect()
    }

    pub(super) fn apply_plugin_mutations(&mut self) {
        let outermost = self.plugin_mutation_rounds.is_none();
        while self.plugin_mutation_rounds.unwrap_or(0) < PLUGIN_MUTATION_ROUNDS {
            let envelopes: Vec<crate::plugin::PluginMutationEnvelope> =
                self.plugin_host.drain_mutation_envelopes().collect();
            if envelopes.is_empty() {
                break;
            }
            self.plugin_mutation_rounds = Some(self.plugin_mutation_rounds.unwrap_or(0) + 1);
            let mut applied = 0_usize;
            let mut failures: Vec<(usize, String)> = Vec::new();
            for envelope in envelopes {
                let origin = envelope.origin;
                if envelope.callback_start {
                    self.close_plugin_undo_groups();
                }
                if let Some(gen) = origin {
                    if !self.plugin_host.is_generation_active(gen) {
                        match &envelope.mutation {
                            PluginMutation::CreateBuffer { id, .. } => {
                                self.release_plugin_creation_ids([id.get()]);
                            }
                            #[cfg(feature = "terminal_emulation")]
                            PluginMutation::OpenTerminal { id, .. } => {
                                self.release_plugin_creation_ids([id.get()]);
                            }
                            _ => {}
                        }
                        continue;
                    }
                }
                if let PluginMutation::Completion { id, span } = envelope.mutation {
                    let first = applied.saturating_sub(span);
                    let error = failures
                        .iter()
                        .find(|(index, _)| *index >= first)
                        .map(|(_, message)| message.as_str());
                    self.call_plugins(|editor| editor.plugin_host.complete_callback(id, error));
                    continue;
                }
                if !matches!(
                    envelope.mutation,
                    PluginMutation::Log { .. }
                        | PluginMutation::Notify { .. }
                        | PluginMutation::NotifyTimed { .. }
                        | PluginMutation::StartJob { .. }
                        | PluginMutation::JobInput { .. }
                        | PluginMutation::JobCloseStdin(_)
                        | PluginMutation::StopJob(_)
                        | PluginMutation::Git { .. }
                ) {
                    self.request_frame();
                }
                let source = origin.and_then(|gen| self.plugin_host.text_change_source(gen));
                let mark = self.state.notifications.failure_mark();
                crate::document::ops::with_text_change_source(source, || {
                    if !Self::joins_undo_group(&envelope.mutation) {
                        self.close_plugin_undo_groups();
                    }
                    self.apply_plugin_mutation(envelope.mutation, origin);
                });
                if let Some(message) = self.state.notifications.failure_since(mark) {
                    failures.push((applied, message));
                }
                applied += 1;
            }
            self.close_plugin_undo_groups();
        }
        if outermost {
            if self.plugin_mutation_rounds.take() == Some(PLUGIN_MUTATION_ROUNDS)
                && self.plugin_host.has_queued_mutations()
            {
                self.notify(
                    crate::notification::NotificationType::Error,
                    format!(
                        "plugin mutations kept re-queuing; stopped after {PLUGIN_MUTATION_ROUNDS} rounds"
                    ),
                );
            }
            let visual = self.current_mode.visual_range_kind();
            let focused = self.active_document_id();
            self.plugin_host.reconcile_lua_buffers(|id| {
                let doc = self.document_manager.get_document(DocumentId::new(id))?;
                let selection = lua_buf_selection(doc, visual, doc.id == focused);
                let key = lua_buf_sync_key(doc, &selection);
                Some((key, lua_buf_update(doc, key, None, selection)))
            });
        }
    }

    fn joins_undo_group(mutation: &PluginMutation) -> bool {
        mutation.buffer_change().is_some()
            || matches!(
                mutation,
                PluginMutation::UndoBreak { .. }
                    | PluginMutation::UndoJoin { .. }
                    | PluginMutation::Notify { .. }
                    | PluginMutation::NotifyTimed { .. }
                    | PluginMutation::Log { .. }
                    | PluginMutation::SetWindowScroll { .. }
                    | PluginMutation::SetWindowCursor { .. }
                    | PluginMutation::SetBufferVar { .. }
                    | PluginMutation::SetSelection { .. }
            )
    }

    // Exhaustive on purpose: a new PluginMutation variant must be routed here.
    fn apply_plugin_mutation(
        &mut self,
        mutation: PluginMutation,
        origin: Option<PluginGeneration>,
    ) {
        match mutation {
            PluginMutation::Notify { .. }
            | PluginMutation::NotifyTimed { .. }
            | PluginMutation::Log { .. }
            | PluginMutation::OpenFloat { .. }
            | PluginMutation::CloseFloat { .. }
            | PluginMutation::ExecAction(_)
            | PluginMutation::SetOption { .. }
            | PluginMutation::SetSearchPattern(_)
            | PluginMutation::Yank { .. }
            | PluginMutation::SetSystemClipboard(_)
            | PluginMutation::SetRegister { .. }
            | PluginMutation::RequestRedraw => self.apply_ui_mutation(mutation),
            PluginMutation::UiPrompt { .. }
            | PluginMutation::UiCaptureKey { .. }
            | PluginMutation::UiCancelKey { .. }
            | PluginMutation::UiMessages { .. }
            | PluginMutation::UiStatusRefresh => self.apply_plugin_ui_mutation(mutation, origin),
            PluginMutation::ReplaceLines { .. } | PluginMutation::ReplaceText { .. } => {
                self.apply_buffer_change(&mutation);
            }
            PluginMutation::SetWindowScroll { .. }
            | PluginMutation::SetWindowCursor { .. }
            | PluginMutation::SetWindowOption { .. }
            | PluginMutation::SetBufferVar { .. }
            | PluginMutation::SetSelection { .. } => self.apply_cursor_mutation(mutation),
            PluginMutation::MoveWindow { .. }
            | PluginMutation::ExchangeWindows { .. }
            | PluginMutation::ResizeWindow { .. }
            | PluginMutation::FocusWindow { .. }
            | PluginMutation::CloseWindow { .. }
            | PluginMutation::SetWindowBuffer { .. }
            | PluginMutation::SplitWindow { .. } => self.apply_window_mutation(&mutation),
            PluginMutation::UndoBuffer { .. }
            | PluginMutation::UndoBreak { .. }
            | PluginMutation::UndoJoin { .. }
            | PluginMutation::UndoTree { .. }
            | PluginMutation::UndoGoto { .. } => self.apply_history_mutation(&mutation),
            PluginMutation::SaveBuffer { .. }
            | PluginMutation::SwitchToBuffer(_)
            | PluginMutation::OpenBuffer { .. }
            | PluginMutation::CloseBuffer { .. }
            | PluginMutation::ReloadBuffer { .. }
            | PluginMutation::CreateBuffer { .. }
            | PluginMutation::SetLocationList { .. }
            | PluginMutation::RegisterBufferKind { .. } => {
                self.apply_buffer_mutation(mutation, origin);
            }
            PluginMutation::ResumeSave { request } => self.resume_save(&request),
            PluginMutation::Completion { .. } => self.report_misrouted(),
            PluginMutation::MapKey { .. }
            | PluginMutation::UnmapKey { .. }
            | PluginMutation::MapKeyKind { .. }
            | PluginMutation::UnmapKeyKind { .. }
            | PluginMutation::FeedMappedKeys(_) => {
                self.apply_keymap_mutation(mutation, origin);
            }
            PluginMutation::RegisterFiletype { .. } | PluginMutation::RegisterGrammar { .. } => {
                self.apply_language_mutation(mutation);
            }
            #[cfg(feature = "treesitter")]
            PluginMutation::SetSyntaxQuery { .. }
            | PluginMutation::StartSyntax { .. }
            | PluginMutation::StopSyntax { .. } => self.apply_language_mutation(mutation),
            #[cfg(feature = "lsp")]
            PluginMutation::LspRename { new_name } => self.rename_lsp_symbol(new_name),
            #[cfg(feature = "lsp")]
            PluginMutation::LspRegisterServer { language, config } => {
                self.register_lsp_server(language, config);
            }
            #[cfg(feature = "lsp")]
            PluginMutation::LspRequest { .. }
            | PluginMutation::LspNotify { .. }
            | PluginMutation::LspCancel { .. }
            | PluginMutation::LspSubscribe { .. } => self.apply_lsp_mutation(mutation),
            PluginMutation::AddAnnotation { .. }
            | PluginMutation::UpdateAnnotation { .. }
            | PluginMutation::SetAnnotations { .. }
            | PluginMutation::Unannotate { .. } => {
                self.apply_annotation_mutation(mutation);
            }
            PluginMutation::RegisterAnnotationAction { .. }
            | PluginMutation::RegisterKindDefaults { .. }
            | PluginMutation::UnloadPlugin { .. } => {
                self.apply_registry_mutation(mutation);
            }
            PluginMutation::SetHighlightGroup { .. } | PluginMutation::ResetHighlightGroups => {
                self.apply_highlight_mutation(mutation);
            }
            PluginMutation::StartJob { .. }
            | PluginMutation::JobInput { .. }
            | PluginMutation::JobCloseStdin(_)
            | PluginMutation::StopJob(_)
            | PluginMutation::Git { .. } => self.apply_job_mutation(mutation, origin),
            #[cfg(feature = "terminal_emulation")]
            PluginMutation::OpenTerminal { .. } | PluginMutation::TermInput { .. } => {
                self.apply_terminal_mutation(mutation);
            }
        }
    }

    fn apply_location_list(
        &mut self,
        buf: DocumentId,
        entries: Vec<crate::document::LocationEntry>,
    ) {
        if let Some(doc) = self.document_manager.get_document_mut(buf) {
            if let Err(error) = doc.replace_location_list_entries(entries) {
                self.notify(crate::notification::NotificationType::Error, error);
            }
        }
    }

    // Reached only if apply_plugin_mutation routes a variant to the wrong group.
    pub(super) fn report_misrouted(&mut self) {
        self.notify(
            crate::notification::NotificationType::Error,
            "internal error: plugin mutation misrouted".to_string(),
        );
    }

    fn drop_plugin_write(&mut self, buf: crate::document::DocumentId, write: &str) {
        self.notify(
            super::ops::notify::NotificationDelivery::LogOnly(
                crate::notification::NotificationType::Info,
            ),
            format!("plugin {write} skipped: buffer {} is closed", buf.get()),
        );
    }

    fn apply_ui_mutation(&mut self, mutation: PluginMutation) {
        match mutation {
            PluginMutation::Notify { message, level } => {
                self.notify(level, message);
            }
            PluginMutation::NotifyTimed {
                message,
                level,
                timeout_ms,
                id,
            } => {
                let ttl = match timeout_ms {
                    Some(0) => None,
                    Some(ms) => Some(std::time::Duration::from_millis(ms)),
                    None => Some(level.ttl()),
                };
                self.state
                    .notifications
                    .notify_timed(level, message, ttl, id);
            }
            PluginMutation::Log { message, level } => {
                self.notify(
                    super::ops::notify::NotificationDelivery::LogOnly(level),
                    message,
                );
            }
            PluginMutation::OpenFloat { id, float } => self.plugin_floats.open(id, float),
            PluginMutation::CloseFloat { id } => {
                self.plugin_floats.close(id);
            }
            PluginMutation::ExecAction(action) => {
                self.handle_action(&action);
            }
            PluginMutation::SetOption { buf, name, value } => {
                self.plugin_set_option(buf, &name, &value);
            }
            PluginMutation::SetSearchPattern(pattern) => {
                self.set_search_pattern(pattern.as_deref());
            }
            PluginMutation::Yank { text, kind } => {
                let text = crate::clipboard::normalize_newlines(&text);
                let chars = text
                    .chars()
                    .map(crate::character::Character::from)
                    .collect();
                self.yank(crate::clipboard::Clip::new(chars, kind));
            }
            PluginMutation::SetRegister { slot, text, kind } => {
                if text.is_empty() {
                    self.registers.named.clear(slot);
                } else {
                    let chars = text
                        .chars()
                        .map(crate::character::Character::from)
                        .collect();
                    self.registers
                        .named
                        .set(slot, crate::clipboard::Clip::new(chars, kind));
                }
                self.registers.revision += 1;
            }
            PluginMutation::SetSystemClipboard(text) => {
                if !crate::clipboard::write_system_clipboard_text(&text) {
                    self.notify(
                        crate::notification::NotificationType::Error,
                        "system clipboard write failed".to_string(),
                    );
                }
            }
            PluginMutation::RequestRedraw => self.request_full_redraw(),
            _ => self.report_misrouted(),
        }
    }

    fn open_plugin_undo_group(&mut self, buf: DocumentId) {
        if self.plugin_undo_groups.contains(&buf) {
            return;
        }
        if let Some(doc) = self.document_manager.get_document_mut(buf) {
            doc.begin_transaction("Plugin edit");
            self.plugin_undo_groups.push(buf);
        }
    }

    fn close_plugin_undo_groups(&mut self) {
        for buf in std::mem::take(&mut self.plugin_undo_groups) {
            if let Some(doc) = self.document_manager.get_document_mut(buf) {
                doc.commit_transaction();
            }
        }
    }

    fn apply_history_mutation(&mut self, mutation: &PluginMutation) {
        match *mutation {
            PluginMutation::UndoBuffer { buf, count, redo } => {
                self.replay_history(buf, Some(count), !redo);
            }
            PluginMutation::UndoBreak { buf } => {
                if let Some(doc) = self.document_manager.get_document_mut(buf) {
                    doc.checkpoint_edit_session();
                }
            }
            PluginMutation::UndoJoin { buf } => {
                if let Some(doc) = self.document_manager.get_document_mut(buf) {
                    doc.join_next_edit();
                }
            }
            PluginMutation::UndoTree {
                buf,
                ref callback,
                ref owner,
            } => self.plugin_undo_tree(buf, callback, owner.as_deref()),
            PluginMutation::UndoGoto { buf, seq } => self.undo_goto_document(buf, seq),
            _ => self.report_misrouted(),
        }
    }

    fn plugin_undo_tree(
        &mut self,
        buf: DocumentId,
        callback: &mlua::RegistryKey,
        owner: Option<&str>,
    ) {
        let nodes = self
            .document_manager
            .get_document(buf)
            .map(|doc| doc.history.undo_nodes().collect::<Vec<_>>())
            .ok_or_else(|| format!("buffer {buf} is closed"));
        self.call_plugins(|editor| {
            editor
                .plugin_host
                .complete_undo_tree(callback, owner, nodes);
        });
    }

    fn apply_buffer_change(&mut self, mutation: &PluginMutation) {
        let Some((buf, operation, change)) = mutation.buffer_change() else {
            self.report_misrouted();
            return;
        };
        if operation == "text edit" {
            self.open_plugin_undo_group(buf);
        }
        let Some(doc) = self.document_manager.get_document_mut(buf) else {
            self.drop_plugin_write(buf, operation);
            return;
        };
        change.apply(BufferTarget::Document(doc));
    }

    fn apply_cursor_mutation(&mut self, mutation: PluginMutation) {
        match mutation {
            PluginMutation::SetWindowScroll {
                win,
                top,
                top_visual,
                left,
                duration,
            } => {
                self.set_window_scroll(
                    crate::split::window::WindowId::new(win),
                    top,
                    left,
                    top_visual,
                    duration,
                );
            }
            PluginMutation::SetWindowCursor { win, buf, chars } => {
                self.set_window_cursor(crate::split::window::WindowId::new(win), buf, chars);
            }
            PluginMutation::SetBufferVar { buf, key, value } => {
                self.plugin_set_buffer_var(buf, key, value);
            }
            PluginMutation::SetSelection { buf, regions } => {
                self.plugin_set_selection(buf, regions);
            }
            PluginMutation::SetWindowOption { win, name, value } => {
                if let Err(err) = self.set_option(
                    &name,
                    value.as_deref(),
                    crate::command_line::settings::resolver::OptionScope::Window(
                        crate::split::window::WindowId::new(win),
                    ),
                ) {
                    self.notify(
                        crate::notification::NotificationType::Warning,
                        format!("window {win}: {}", err.message),
                    );
                }
            }
            _ => self.report_misrouted(),
        }
    }

    fn apply_window_mutation(&mut self, mutation: &PluginMutation) {
        match *mutation {
            PluginMutation::MoveWindow { win, direction } => {
                let id = win.map_or_else(
                    || self.split_tree.focused_window_id(),
                    crate::split::window::WindowId::new,
                );
                self.move_window(id, direction);
            }
            PluginMutation::ExchangeWindows { first, second } => {
                let first_id = crate::split::window::WindowId::new(first);
                let second_id = crate::split::window::WindowId::new(second);
                if !self.exchange_windows(first_id, second_id) {
                    self.notify(
                        crate::notification::NotificationType::Warning,
                        format!("windows {first} and {second} could not be exchanged"),
                    );
                }
            }
            PluginMutation::ResizeWindow {
                win,
                direction,
                delta,
                duration,
            } => {
                if let Some(ms) = duration {
                    self.split_motion.set_next_duration(ms);
                }
                self.resize_window(crate::split::window::WindowId::new(win), direction, delta);
            }
            PluginMutation::FocusWindow { win } => {
                self.focus_window(crate::split::window::WindowId::new(win));
            }
            PluginMutation::CloseWindow { win } => {
                if !self.close_window(crate::split::window::WindowId::new(win)) {
                    self.notify(
                        crate::notification::NotificationType::Warning,
                        format!("window {win} could not be closed"),
                    );
                }
            }
            PluginMutation::SetWindowBuffer { win, buf } => {
                let id = crate::split::window::WindowId::new(win);
                if !self.window_accepts_buffer(id, buf) {
                    self.notify(
                        crate::notification::NotificationType::Warning,
                        format!("window {win} cannot show buffer {}", buf.get()),
                    );
                } else if id == self.split_tree.focused_window_id() {
                    self.focus_window_showing(id, buf);
                } else {
                    self.show_in_window(id, buf);
                }
            }
            PluginMutation::SplitWindow {
                win,
                target,
                direction,
                buf,
                size,
                focus,
            } => {
                let request = super::ops::windows::PluginSplit {
                    new: crate::split::window::WindowId::new(win),
                    target: crate::split::window::WindowId::new(target),
                    direction,
                    buf,
                    size,
                    focus,
                };
                if let Err(reason) = self.split_window_for_plugin(&request) {
                    self.plugin_host
                        .lua_note_window_failure(win, reason.clone());
                    self.notify(
                        crate::notification::NotificationType::Warning,
                        format!("window {win} could not be created: {reason}"),
                    );
                }
            }
            _ => self.report_misrouted(),
        }
    }

    fn apply_buffer_mutation(
        &mut self,
        mutation: PluginMutation,
        origin: Option<PluginGeneration>,
    ) {
        match mutation {
            PluginMutation::SetLocationList { buf, entries } => {
                self.apply_location_list(buf, entries);
            }
            PluginMutation::SaveBuffer {
                buf,
                force,
                path,
                no_hooks,
            } => {
                self.plugin_save_buffer(buf, force, path, no_hooks);
            }
            PluginMutation::SwitchToBuffer(id) => self.plugin_switch_to_buffer(id),
            PluginMutation::OpenBuffer { id, path } => self.open_plugin_file(id, path),
            PluginMutation::CloseBuffer { buf, force } => self.plugin_close_buffer(buf, force),
            PluginMutation::ReloadBuffer { buf, force } => self.plugin_reload_buffer(buf, force),
            PluginMutation::CreateBuffer {
                id,
                kind,
                title,
                lines,
                vars,
            } => {
                self.create_buffer(id, &kind, title.as_deref(), &lines, vars);
            }
            PluginMutation::RegisterBufferKind {
                name,
                read_only,
                close,
                key_fallback,
                display_name,
                help_lines,
                has_on_close,
                has_on_action,
                has_on_save,
            } => {
                self.register_buffer_kind(
                    BufferKindSpec {
                        name,
                        read_only,
                        close,
                        key_fallback,
                        display_name,
                        help_lines,
                        has_on_close,
                        has_on_action,
                        has_on_save,
                    },
                    origin,
                );
            }
            _ => self.report_misrouted(),
        }
    }

    fn create_buffer(
        &mut self,
        id: crate::document::DocumentId,
        kind: &str,
        title: Option<&str>,
        lines: &[String],
        vars: Vec<(String, crate::annotations::value::Value)>,
    ) {
        let Some(descriptor) = self.buffer_kinds.get_by_name(kind) else {
            self.fail_plugin_creation(id, format!("unknown buffer kind '{kind}'"));
            self.notify(
                crate::notification::NotificationType::Error,
                format!("unknown buffer kind '{kind}'"),
            );
            return;
        };
        let is_scratch = descriptor.id() == crate::document::runtime::BufferKindId::SCRATCH;
        let Some(reservation) = self.claim_buffer_creation(id) else {
            return;
        };
        let mut document = if is_scratch {
            crate::document::Document::new_scratch(
                reservation.id(),
                title.unwrap_or("scratch").to_string(),
                lines,
            )
        } else {
            let mut document = match crate::document::Document::new(reservation.id()) {
                Ok(document) => document,
                Err(error) => {
                    self.plugin_creation_failed(id, error);
                    return;
                }
            };
            document.kind = crate::document::kind::BufferKind::new(descriptor);
            document.state = crate::document::runtime::StateSlot::new(
                crate::document::runtime::PLUGIN_BUFFER_STATE_KEY,
                crate::document::runtime::PluginBufferState,
            );
            let text = lines.join("\n");
            if !text.is_empty() {
                document.replace_content(&text, crate::document::ops::ContentKind::Load);
            }
            document
        };
        document.set_handle(reservation.handle());
        document.initialize_vars(vars);
        if let Some(title_str) = title {
            document.set_var(
                "title".to_string(),
                crate::annotations::value::Value::Str(title_str.to_string()),
            );
        }
        let draft = match crate::document::manager::DocumentDraft::new(reservation, document) {
            Ok(draft) => draft,
            Err(error) => {
                self.plugin_creation_failed(id, error);
                return;
            }
        };
        if let Err(error) = self.open_plugin_draft(draft) {
            self.plugin_creation_failed(id, error);
        }
    }

    fn open_plugin_file(&mut self, id: crate::document::DocumentId, path: String) {
        let Some(reservation) = self.claim_buffer_creation(id) else {
            return;
        };
        if let Err(error) = self.open_reserved_file(reservation, path) {
            self.plugin_creation_failed(id, error);
        }
    }

    pub(super) fn plugin_creation_failed(
        &mut self,
        id: crate::document::DocumentId,
        error: crate::error::RiftError,
    ) {
        self.fail_plugin_creation(id, error.message.clone());
        self.notify_error(error);
    }

    fn fail_plugin_creation(&self, id: crate::document::DocumentId, reason: String) {
        self.plugin_host.lua_note_creation_failure(id.get(), reason);
    }

    fn register_buffer_kind(&mut self, spec: BufferKindSpec, origin: Option<PluginGeneration>) {
        let BufferKindSpec {
            name,
            read_only,
            close,
            key_fallback,
            display_name,
            help_lines,
            has_on_close,
            has_on_action,
            has_on_save,
        } = spec;
        if !has_on_close {
            self.notify(
                crate::notification::NotificationType::Error,
                format!("buffer kind '{name}' requires on_close"),
            );
            return;
        }
        let Some(owner) = self.buffer_kind_owner(&name, origin) else {
            return;
        };
        let close_policy = match parse_close_policy(close.as_deref()) {
            Ok(policy) => policy,
            Err(invalid) => {
                self.notify(
                    crate::notification::NotificationType::Error,
                    format!("buffer kind '{name}' has invalid close policy: '{invalid}'"),
                );
                return;
            }
        };
        let key_fallback_policy = match parse_key_fallback_policy(key_fallback.as_deref()) {
            Ok(policy) => policy,
            Err(invalid) => {
                self.notify(
                    crate::notification::NotificationType::Error,
                    format!("buffer kind '{name}' has invalid key_fallback policy: '{invalid}'"),
                );
                return;
            }
        };
        let result = self.buffer_kinds.register_runtime(&name, |id| {
            let mut policies = crate::document::runtime::BufferPolicies::file_default();
            policies.read_only = read_only;
            policies.close = close_policy;
            policies.language_services = crate::document::runtime::LanguageServicesPolicy::Virtual;
            policies.key_fallback = key_fallback_policy;
            crate::document::runtime::KindDescriptor {
                id,
                name: name.clone().into_boxed_str(),
                policies,
                action_dispatch: if has_on_action {
                    crate::document::runtime::ActionDispatch::Lua
                } else {
                    crate::document::runtime::ActionDispatch::Disabled
                },
                save_dispatch: if has_on_save {
                    crate::document::runtime::SaveDispatch::Lua
                } else {
                    crate::document::runtime::SaveDispatch::Disabled
                },
                reload_dispatch: crate::document::runtime::ReloadDispatch::Unsupported,
                display_name: display_name.clone().map_or(
                    crate::document::runtime::DisplayNameStrategy::KindName,
                    |label| {
                        crate::document::runtime::DisplayNameStrategy::Label(label.into_boxed_str())
                    },
                ),
                help_lines: help_lines.clone().map(Into::into),
                on_close: crate::document::runtime::CloseHandler::Lua,
                state_key: crate::document::runtime::PLUGIN_BUFFER_STATE_KEY.id(),
                owner,
                tombstone: None,
            }
        });
        if let Err(error) = result {
            self.notify(
                crate::notification::NotificationType::Error,
                error.to_string(),
            );
        }
    }

    fn buffer_kind_owner(
        &mut self,
        name: &str,
        origin: Option<PluginGeneration>,
    ) -> Option<crate::document::runtime::DescriptorOwner> {
        match origin {
            Some(gen) if self.plugin_host.is_generation_active(gen) => {
                Some(crate::document::runtime::DescriptorOwner::plugin(
                    gen.plugin_id().as_nonzero(),
                    gen.generation(),
                ))
            }
            _ => {
                self.notify(
                    crate::notification::NotificationType::Error,
                    format!("cannot register buffer kind '{name}': no active plugin generation"),
                );
                None
            }
        }
    }

    fn apply_keymap_mutation(
        &mut self,
        mutation: PluginMutation,
        origin: Option<PluginGeneration>,
    ) {
        match mutation {
            PluginMutation::MapKey {
                mode,
                keys,
                action,
                buf,
                nowait,
            } => {
                if let Some(context) = crate::keymap::KeyContext::from_mode(&mode) {
                    self.register_plugin_map(context, buf, &keys, &action, origin, nowait);
                }
            }
            PluginMutation::UnmapKey {
                mode,
                keys,
                buf,
                owner,
            } => {
                if let Some(context) = crate::keymap::KeyContext::from_mode(&mode) {
                    self.remove_plugin_map(context, buf, &keys, owner.or(origin));
                }
            }
            PluginMutation::MapKeyKind {
                kind,
                keys,
                action,
                nowait,
            } => {
                if let Some(kind) = self.buffer_kinds.id_by_name(&kind) {
                    self.register_plugin_map(
                        crate::keymap::KeyContext::Buffer(kind),
                        None,
                        &keys,
                        &action,
                        origin,
                        nowait,
                    );
                }
            }
            PluginMutation::FeedMappedKeys(keys) => {
                for key in keys {
                    self.handle_key_press(key);
                }
            }
            PluginMutation::UnmapKeyKind { kind, keys, owner } => {
                if let Some(kind) = self.buffer_kinds.id_by_name(&kind) {
                    self.remove_plugin_map(
                        crate::keymap::KeyContext::Buffer(kind),
                        None,
                        &keys,
                        owner.or(origin),
                    );
                }
            }
            _ => self.report_misrouted(),
        }
    }

    fn apply_language_mutation(&mut self, mutation: PluginMutation) {
        match mutation {
            PluginMutation::RegisterFiletype { ext, lang_name } => {
                self.language_loader.register_filetype(&ext, &lang_name);
            }
            #[cfg(feature = "treesitter")]
            PluginMutation::SetSyntaxQuery { lang, kind, source } => {
                self.set_syntax_query(&lang, kind, source);
            }
            #[cfg(feature = "treesitter")]
            PluginMutation::StartSyntax { buf, lang } => self.start_syntax(buf, lang.as_deref()),
            #[cfg(feature = "treesitter")]
            PluginMutation::StopSyntax { buf } => self.stop_syntax(buf),
            PluginMutation::RegisterGrammar {
                lang_name,
                so_path,
                fn_name,
            } => self.register_grammar(&lang_name, &so_path, &fn_name),
            _ => self.report_misrouted(),
        }
    }

    #[cfg(feature = "treesitter")]
    fn register_grammar(&mut self, lang_name: &str, so_path: &str, fn_name: &str) {
        if let Err(e) = self
            .language_loader
            .register_grammar(lang_name, so_path, fn_name)
        {
            self.notify(
                crate::notification::NotificationType::Error,
                format!("register_grammar '{lang_name}': {e}"),
            );
        }
    }

    #[cfg(not(feature = "treesitter"))]
    fn register_grammar(&mut self, lang_name: &str, so_path: &str, fn_name: &str) {
        self.notify(crate::notification::NotificationType::Error,
        format!(
            "register_grammar '{lang_name}' ({so_path}:{fn_name}): tree-sitter support is not compiled in"
        ),);
    }

    fn apply_annotation_mutation(&mut self, mutation: PluginMutation) {
        let buf = match &mutation {
            PluginMutation::AddAnnotation { buf, .. }
            | PluginMutation::UpdateAnnotation { buf, .. }
            | PluginMutation::SetAnnotations { buf, .. }
            | PluginMutation::Unannotate { buf, .. } => *buf,
            _ => {
                self.report_misrouted();
                return;
            }
        };
        let Some(doc) = self.document_manager.get_document_mut(buf) else {
            self.drop_plugin_write(buf, "annotation edit");
            return;
        };
        match mutation {
            PluginMutation::AddAnnotation {
                id,
                kind,
                anchor,
                payload,
                presentation,
                actions,
                visible,
                stickiness,
                owner,
                namespace,
                ..
            } => {
                let spec = AnnotationSpec {
                    kind,
                    anchor,
                    payload,
                    presentation,
                    actions,
                    visible,
                    stickiness,
                };
                doc.annotate_with_id(
                    crate::annotations::AnnotationId::new(id),
                    build_annotation(spec, owner, namespace),
                );
            }
            PluginMutation::UpdateAnnotation {
                id,
                payload,
                visible,
                presentation,
                scope,
                ..
            } => update_scoped(doc, id, &scope, payload, visible, presentation),
            PluginMutation::SetAnnotations {
                owner,
                namespace,
                items,
                ..
            } => {
                let scoped: std::sync::Arc<str> = namespace.as_str().into();
                let fresh: Vec<_> = items
                    .into_iter()
                    .map(|spec| build_annotation(spec, owner.clone(), Some(scoped.clone())))
                    .collect();
                doc.set_owned_annotations(&owner, &namespace, fresh);
            }
            PluginMutation::Unannotate {
                scope,
                id,
                namespace,
                kind_prefix,
                ..
            } => unannotate_scoped(
                doc,
                &scope,
                id,
                namespace.as_deref(),
                kind_prefix.as_deref(),
            ),
            _ => {}
        }
    }

    fn apply_registry_mutation(&mut self, mutation: PluginMutation) {
        match mutation {
            PluginMutation::RegisterAnnotationAction {
                kind,
                verb,
                command,
                owner,
            } => self.plugin_register_annotation_action(kind, verb, command, owner),
            PluginMutation::RegisterKindDefaults {
                kind,
                presentation,
                description,
                owner,
            } => {
                self.kind_registry
                    .register_owned(kind, presentation, description, owner);
            }
            PluginMutation::UnloadPlugin { owner } => self.plugin_unload_plugin(&owner),
            _ => self.report_misrouted(),
        }
    }

    fn apply_highlight_mutation(&mut self, mutation: PluginMutation) {
        match mutation {
            PluginMutation::SetHighlightGroup { name, style } => {
                self.state.settings.set_highlight_override(&name, style);
            }
            PluginMutation::ResetHighlightGroups => self.state.settings.clear_highlight_overrides(),
            _ => self.report_misrouted(),
        }
    }

    fn plugin_set_option(&mut self, buf: Option<DocumentId>, name: &str, value: &str) {
        if let Some(buf) = buf {
            if self.document_manager.get_document(buf).is_none() {
                self.drop_plugin_write(buf, "set_option");
                return;
            }
        }
        let scope = buf.map_or(OptionScope::Global, OptionScope::Resolve);
        if let Err(err) = self.set_option(name, Some(value), scope) {
            self.notify_error(err);
        }
    }

    fn plugin_set_buffer_var(
        &mut self,
        buf: DocumentId,
        key: String,
        value: crate::annotations::value::Value,
    ) {
        let Some(doc) = self.document_manager.get_document_mut(buf) else {
            self.drop_plugin_write(buf, "set_buffer_var");
            return;
        };
        doc.set_var(key, value);
    }

    fn plugin_set_selection(&mut self, buf: DocumentId, regions: Vec<crate::selection::Region>) {
        let Some(doc) = self.document_manager.get_document_mut(buf) else {
            self.drop_plugin_write(buf, "set_selection");
            return;
        };
        doc.clear_selection();
        for region in regions {
            doc.bank_region(region);
        }
    }

    fn plugin_save_buffer(
        &mut self,
        buf: DocumentId,
        force: bool,
        path: Option<String>,
        no_hooks: bool,
    ) {
        if self.document_manager.get_document(buf).is_some() {
            self.save_buffer_with_options(buf, path.map(std::path::PathBuf::from), force, no_hooks);
        } else {
            self.drop_plugin_write(buf, "save");
        }
    }

    fn plugin_switch_to_buffer(&mut self, id: DocumentId) {
        if self.document_manager.get_document(id).is_some() {
            let _ = self.focus_document(id);
        }
    }

    fn plugin_close_buffer(&mut self, buf: DocumentId, force: bool) {
        if self.document_manager.get_document(buf).is_none() {
            self.drop_plugin_write(buf, "close_buf");
            return;
        }
        let intent = if force {
            crate::document::manager::RemovalIntent::Force
        } else {
            crate::document::manager::RemovalIntent::Normal
        };
        if let Err(error) = self.close_buffer(buf, intent) {
            self.notify_error(error);
        }
    }

    fn plugin_reload_buffer(&mut self, buf: DocumentId, force: bool) {
        if self.document_manager.get_document(buf).is_none() {
            self.drop_plugin_write(buf, "reload_buf");
        } else if let Err(error) = self.reload_document(buf, force) {
            self.notify_error(error);
        }
    }

    fn register_plugin_map(
        &mut self,
        context: crate::keymap::KeyContext,
        buf: Option<DocumentId>,
        keys: &str,
        action: &str,
        origin: Option<PluginGeneration>,
        nowait: bool,
    ) {
        let (Some(keys), Ok(action)) = (
            crate::key::notation::parse_key_sequence(keys),
            action.parse::<crate::action::Action>(),
        ) else {
            return;
        };
        let map = if let Some(buf) = buf {
            if self.document_manager.get_document(buf).is_none() {
                return;
            }
            self.buffer_keymaps.entry(buf).or_default()
        } else {
            &mut self.keymap
        };
        let owner = origin.map_or(
            crate::keymap::KeyBindingToken::USER,
            PluginGeneration::keymap_owner_token,
        );
        map.register_mapping(context, keys, action, owner, nowait);
    }

    fn remove_plugin_map(
        &mut self,
        context: crate::keymap::KeyContext,
        buf: Option<DocumentId>,
        keys: &str,
        origin: Option<PluginGeneration>,
    ) {
        let map = match buf {
            Some(buf) => self.buffer_keymaps.get_mut(&buf),
            None => Some(&mut self.keymap),
        };
        if let (Some(map), Some(keys)) = (map, crate::key::notation::parse_key_sequence(keys)) {
            let owner = origin.map_or(
                crate::keymap::KeyBindingToken::USER,
                PluginGeneration::keymap_owner_token,
            );
            map.unregister_mapping(context, &keys, owner);
        }
    }

    fn plugin_register_annotation_action(
        &mut self,
        kind: String,
        verb: String,
        command: Option<String>,
        owner: Option<String>,
    ) {
        use crate::annotations::registry::Handler;
        let handler = command.map_or(Handler::Lua, Handler::Command);
        self.dispatch_registry
            .register_owned(kind, verb, handler, owner);
    }

    fn plugin_unload_plugin(&mut self, owner: &str) {
        self.dispatch_registry.remove_owner(owner);
        self.plugin_ui_unload(owner);
        self.kind_registry.remove_owner(owner);
        let ids: Vec<DocumentId> = self
            .document_manager
            .documents_iter()
            .map(|d| d.id)
            .collect();
        for id in ids {
            if let Some(doc) = self.document_manager.get_document_mut(id) {
                doc.unannotate_where(|a| {
                    matches!(&a.owner, crate::annotations::AnnotationOwner::Plugin(name) if &**name == owner)
                });
            }
        }
    }
}

const fn annotation_anchor(
    anchor: &crate::plugin::AnnotationAnchorSpec,
) -> crate::annotations::Anchor {
    use crate::annotations::Anchor;
    use crate::plugin::AnnotationAnchorSpec;
    match *anchor {
        AnnotationAnchorSpec::Line(l) => Anchor::Line(l),
        AnnotationAnchorSpec::Point(p) => Anchor::point(p),
        AnnotationAnchorSpec::Range(s, e) => Anchor::range(s, e),
    }
}

fn update_scoped(
    doc: &mut crate::document::Document,
    id: u64,
    scope: &crate::plugin::AnnotationScope,
    payload: Option<crate::annotations::value::Value>,
    visible: Option<bool>,
    presentation: Option<crate::annotations::presentation::Presentation>,
) {
    let id = crate::annotations::AnnotationId::new(id);
    if !doc
        .annotations
        .get(id)
        .is_some_and(|a| scope.allows(&a.owner))
    {
        return;
    }
    doc.update_annotation(id, |a| {
        if let Some(p) = payload {
            a.payload = p;
        }
        if let Some(v) = visible {
            a.visible = v;
        }
        if let Some(pres) = presentation {
            a.presentation = Some(pres);
        }
    });
}

fn unannotate_scoped(
    doc: &mut crate::document::Document,
    scope: &crate::plugin::AnnotationScope,
    id: Option<u64>,
    namespace: Option<&str>,
    kind_prefix: Option<&str>,
) {
    doc.unannotate_where(|a| {
        scope.allows(&a.owner)
            && id.is_none_or(|id| a.id.get() == id)
            && namespace.is_none_or(|ns| a.namespace.as_deref() == Some(ns))
            && kind_prefix.is_none_or(|prefix| a.kind.as_str().starts_with(prefix))
    });
}

fn build_annotation(
    spec: AnnotationSpec,
    owner: crate::annotations::AnnotationOwner,
    namespace: Option<std::sync::Arc<str>>,
) -> crate::annotations::Annotation {
    use crate::annotations::{action::Action, kind::Kind, Annotation, Stickiness};
    let mut ann = Annotation::new(Kind::new(spec.kind), annotation_anchor(&spec.anchor), owner)
        .with_payload(spec.payload)
        .with_visible(spec.visible)
        .with_namespace(namespace)
        .with_actions(
            spec.actions
                .into_iter()
                .map(|(verb, default)| {
                    let a = Action::new(verb);
                    if default {
                        a.with_default()
                    } else {
                        a
                    }
                })
                .collect(),
        );
    if matches!(spec.stickiness.as_deref(), Some("persist")) {
        ann = ann.with_stickiness(Stickiness::Persist);
    }
    if let Some(pres) = spec.presentation {
        ann = ann.with_presentation(pres);
    }
    ann
}

fn parse_close_policy(value: Option<&str>) -> Result<crate::document::runtime::ClosePolicy, &str> {
    match value {
        Some("discard" | "discard_dirty") => {
            Ok(crate::document::runtime::ClosePolicy::DiscardDirty)
        }
        Some("confirm" | "confirm_dirty") | None => {
            Ok(crate::document::runtime::ClosePolicy::ConfirmDirty)
        }
        Some(invalid) => Err(invalid),
    }
}

fn parse_key_fallback_policy(
    value: Option<&str>,
) -> Result<crate::document::runtime::KeyFallback, &str> {
    match value {
        Some("global") => Ok(crate::document::runtime::KeyFallback::Global),
        Some("none") => Ok(crate::document::runtime::KeyFallback::None),
        Some("normal") | None => Ok(crate::document::runtime::KeyFallback::Normal),
        Some(invalid) => Err(invalid),
    }
}

// Grouped so register_buffer_kind stays under the argument-count lint.
struct BufferKindSpec {
    name: String,
    read_only: crate::document::runtime::ReadOnlyPolicy,
    close: Option<String>,
    key_fallback: Option<String>,
    display_name: Option<String>,
    help_lines: Option<Vec<String>>,
    has_on_close: bool,
    has_on_action: bool,
    has_on_save: bool,
}
