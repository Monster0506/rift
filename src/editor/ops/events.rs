use super::super::Editor;
use crate::plugin::events::{EventPayload, SaveDecision};
use crate::term::TerminalBackend;

#[repr(transparent)]
pub(crate) struct EditorEvent(EventPayload);

impl EditorEvent {
    pub(crate) const fn payload(&self) -> &EventPayload {
        &self.0
    }

    #[cfg(test)]
    pub(crate) const fn for_test(payload: EventPayload) -> Self {
        Self(payload)
    }
}

fn same_subject(a: &EventPayload, b: &EventPayload) -> bool {
    use EventPayload as E;
    match (a, b) {
        (E::BufOpen { buf: x, .. }, E::BufOpen { buf: y, .. })
        | (E::TextChanged { buf: x, .. }, E::TextChanged { buf: y, .. })
        | (E::BufModifiedSet { buf: x, .. }, E::BufModifiedSet { buf: y, .. })
        | (E::SearchChanged { buf: x, .. }, E::SearchChanged { buf: y, .. })
        | (E::CursorMoved { buf: x, .. }, E::CursorMoved { buf: y, .. })
        | (E::SelectionChanged { buf: x, .. }, E::SelectionChanged { buf: y, .. }) => x == y,
        #[cfg(feature = "treesitter")]
        (E::SyntaxUpdated { buf: x, .. }, E::SyntaxUpdated { buf: y, .. }) => x == y,
        #[cfg(feature = "terminal_emulation")]
        (E::TermOutput { buf: x, .. }, E::TermOutput { buf: y, .. }) => x == y,
        #[cfg(feature = "lsp")]
        (E::DiagnosticsChanged { uri: x, .. }, E::DiagnosticsChanged { uri: y, .. }) => x == y,
        #[cfg(feature = "lsp")]
        (
            E::LspProgress {
                language: lx,
                server_name: sx,
                ..
            },
            E::LspProgress {
                language: ly,
                server_name: sy,
                ..
            },
        ) => lx == ly && sx == sy,
        (E::WindowResized { .. }, E::WindowResized { .. }) => true,
        _ => false,
    }
}

fn delivered_at_frame(payload: &EventPayload) -> bool {
    match payload {
        EventPayload::BufOpen { .. }
        | EventPayload::TextChanged { .. }
        | EventPayload::BufModifiedSet { .. }
        | EventPayload::SearchChanged { .. }
        | EventPayload::TextYank { .. }
        | EventPayload::CursorMoved { .. }
        | EventPayload::SelectionChanged { .. }
        | EventPayload::WindowResized { .. } => true,
        #[cfg(feature = "treesitter")]
        EventPayload::SyntaxUpdated { .. } => true,
        #[cfg(feature = "terminal_emulation")]
        EventPayload::TermOpen { .. }
        | EventPayload::TermOutput { .. }
        | EventPayload::TermExit { .. } => true,
        _ => is_lsp_frame_event(payload),
    }
}

#[cfg(feature = "lsp")]
const fn is_lsp_frame_event(payload: &EventPayload) -> bool {
    matches!(
        payload,
        EventPayload::DiagnosticsChanged { .. } | EventPayload::LspProgress { .. }
    )
}

#[cfg(not(feature = "lsp"))]
const fn is_lsp_frame_event(_payload: &EventPayload) -> bool {
    false
}

impl<T: TerminalBackend> Editor<T> {
    pub(crate) fn raise(&mut self, payload: EventPayload) -> SaveDecision {
        let event = EditorEvent(payload);
        if let EventPayload::CursorHold { now, .. } = event.payload() {
            self.call_plugins(|editor| {
                editor.plugin_host.dispatch(&event);
                editor.plugin_host.fire_due_lua_timers(*now);
            });
            return SaveDecision::Proceed;
        }
        if !self.plugin_host.wants_event(event.payload().name()) {
            self.plugin_host.skip_event(event.payload());
            return SaveDecision::Proceed;
        }
        if event.payload().is_cancelable() {
            return self.call_plugins(|editor| editor.plugin_host.dispatch(&event));
        }
        let mut event = event;
        if delivered_at_frame(event.payload()) {
            if let Some(queued) = self
                .frame_events
                .iter_mut()
                .find(|queued| same_subject(queued.payload(), event.payload()))
            {
                if let (
                    EventPayload::TextChanged {
                        changes: earlier,
                        truncated: earlier_truncated,
                        ..
                    },
                    EventPayload::TextChanged {
                        changes, truncated, ..
                    },
                ) = (&mut queued.0, &mut event.0)
                {
                    earlier.append(changes);
                    *changes = std::mem::take(earlier);
                    *truncated |= *earlier_truncated;
                }
                *queued = event;
            } else {
                self.frame_events.push(event);
            }
        } else {
            self.dispatch_events(&[event]);
        }
        SaveDecision::Proceed
    }

    pub(super) fn raise_save_pre(
        &mut self,
        buf: crate::document::DocumentId,
        path: Option<std::path::PathBuf>,
    ) -> SaveDecision {
        self.raise(EventPayload::BufSavePre { buf, path })
    }

    pub(crate) fn wants_event(&self, name: &str) -> bool {
        self.plugin_host.wants_event(name)
    }

    pub(in crate::editor) fn deliver_buffer_open(&mut self, id: crate::document::DocumentId) {
        if let Some(index) = self.frame_events.iter().position(
            |event| matches!(event.payload(), EventPayload::BufOpen { buf, .. } if *buf == id),
        ) {
            let event = self.frame_events.remove(index);
            self.dispatch_events(&[event]);
        }
    }

    pub(in crate::editor) fn raise_buf_open(&mut self, id: crate::document::DocumentId) {
        if !self.wants_event("BufOpen") {
            return;
        }
        let Some(doc) = self.document_manager.get_document(id) else {
            return;
        };
        let path = doc.path().map(std::path::Path::to_path_buf);
        let filetype = doc
            .syntax
            .as_ref()
            .map(|s| s.language_name.clone())
            .or_else(|| {
                path.as_deref()
                    .and_then(|p| self.language_loader.language_name_for_file(p))
            });
        let kind = doc.kind.kind_str().to_string();
        self.raise(EventPayload::BufOpen {
            buf: id,
            path,
            filetype,
            kind,
        });
    }

    #[cfg(feature = "plugins")]
    pub(in crate::editor) fn raise_buf_close(
        &mut self,
        id: crate::document::DocumentId,
        removed: &crate::document::Document,
    ) {
        self.plugin_host.forget_buffer(id);
        if !self.wants_event("BufClose") {
            return;
        }
        self.raise(EventPayload::BufClose {
            id,
            path: removed.path().map(std::path::Path::to_path_buf),
            name: removed.display_name().into_owned(),
            kind: removed.kind.kind_str().to_string(),
        });
    }

    #[cfg(feature = "plugins")]
    pub(in crate::editor) fn raise_buf_close_pre(
        &mut self,
        id: crate::document::DocumentId,
    ) -> Option<String> {
        if !self.wants_event("BufClosePre") {
            return None;
        }
        let doc = self.document_manager.get_document(id)?;
        let payload = EventPayload::BufClosePre {
            buf: id,
            path: doc.path().map(std::path::Path::to_path_buf),
            name: doc.display_name().into_owned(),
            dirty: doc.is_dirty(),
        };
        match self.raise(payload) {
            SaveDecision::Cancel(reason) => {
                Some(reason.unwrap_or_else(|| "buffer close cancelled".to_string()))
            }
            _ => None,
        }
    }

    #[cfg(feature = "plugins")]
    pub(in crate::editor) fn window_for_event(
        &self,
        buf: crate::document::DocumentId,
    ) -> Option<u64> {
        let focused = self.split_tree.focused_window_id();
        if self
            .split_tree
            .get_window(focused)
            .is_some_and(|window| window.document_id == buf)
        {
            return Some(focused.get());
        }
        self.split_tree
            .windows_for_document(buf)
            .into_iter()
            .map(crate::split::window::WindowId::get)
            .min()
    }

    #[cfg(feature = "plugins")]
    pub(in crate::editor) fn selection_views(
        &self,
        buf: crate::document::DocumentId,
    ) -> Vec<crate::plugin::events::SelectionView> {
        let Some(doc) = self.document_manager.get_document(buf) else {
            return Vec::new();
        };
        let visual = self.current_mode.visual_range_kind();
        let focused = doc.id == self.active_document_id();
        super::super::plugin_ops::lua_buf_selection(doc, visual, focused)
            .into_iter()
            .map(|region| crate::plugin::events::SelectionView {
                anchor: doc.buffer().char_to_row_byte_col(region.anchor),
                head: doc.buffer().char_to_row_byte_col(region.cursor),
                kind: region.kind,
            })
            .collect()
    }

    #[cfg(feature = "terminal_emulation")]
    pub(in crate::editor) fn raise_term_output(&mut self, buf: crate::document::DocumentId) {
        if !self.wants_event("TermOutput") {
            return;
        }
        let Some(live) = self
            .document_manager
            .get_document(buf)
            .and_then(crate::document::Document::terminal_live)
        else {
            return;
        };
        let counters = live.counters();
        self.raise(EventPayload::TermOutput {
            buf,
            history: counters.history,
            total_scrolled: counters.total_scrolled,
            epoch: counters.epoch,
        });
    }

    #[cfg(feature = "treesitter")]
    pub(crate) fn raise_syntax_updated(&mut self, buf: crate::document::DocumentId) {
        let lang = self
            .document_manager
            .get_document(buf)
            .and_then(|doc| doc.syntax.as_ref())
            .map(|syntax| syntax.language_name.clone());
        self.raise(EventPayload::SyntaxUpdated { buf, lang });
    }

    pub(in crate::editor) fn dispatch_frame_events(&mut self) {
        let mut events = std::mem::take(&mut self.frame_events);
        crate::perf_span!(
            "plugin_dispatch_buffer_changes",
            crate::perf::PerfFields::default()
        );
        self.dispatch_events(&events);
        if self.frame_events.is_empty() && events.capacity() > self.frame_events.capacity() {
            events.clear();
            self.frame_events = events;
        }
    }

    fn dispatch_events(&mut self, events: &[EditorEvent]) {
        if events.is_empty() {
            return;
        }
        self.call_plugins(|editor| {
            for event in events {
                editor.plugin_host.dispatch(event);
            }
        });
    }
}
