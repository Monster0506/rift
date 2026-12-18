use super::ops::windows::PanelSplit;
use super::Editor;
use super::{PanelKind, PanelLayout};
use crate::document::{DirectoryDiff, DirectoryTransfer, TransferKind};
use crate::term::TerminalBackend;

#[derive(Debug, Clone)]
pub(super) struct PendingExplorerPreview {
    path: std::path::PathBuf,
    pub(super) job_id: usize,
}

pub(super) struct ExplorerRegister {
    entries: Vec<DirectoryTransfer>,
    detached: bool,
}

impl<T: TerminalBackend> Editor<T> {
    pub(super) fn set_explorer_register(&mut self, entries: Option<Vec<DirectoryTransfer>>) {
        if let Some(entries) = entries.filter(|entries| !entries.is_empty()) {
            self.explorer_register = Some(ExplorerRegister::new(entries));
        }
    }
}

impl ExplorerRegister {
    pub(super) const fn new(entries: Vec<DirectoryTransfer>) -> Self {
        Self {
            entries,
            detached: false,
        }
    }

    fn is_attached_cut(&self) -> bool {
        !self.detached
            && self
                .entries
                .first()
                .is_some_and(|entry| entry.kind == TransferKind::Move)
    }

    fn covers(&self, diff: &DirectoryDiff) -> bool {
        self.is_attached_cut()
            && diff.renames.is_empty()
            && diff.transfers.is_empty()
            && diff.creates.is_empty()
            && self.entries.len() == diff.deletes.len()
            && {
                let sources: std::collections::HashSet<_> =
                    self.entries.iter().map(|entry| &entry.source).collect();
                diff.deletes.iter().all(|path| sources.contains(path))
            }
    }
}

impl<T: TerminalBackend> Editor<T> {
    pub(super) fn reload_directory_buffer(
        &mut self,
        doc_id: crate::document::DocumentId,
        new_path: std::path::PathBuf,
    ) {
        let show_hidden = self
            .document_manager
            .get_document(doc_id)
            .and_then(super::super::document::Document::directory_show_hidden)
            .unwrap_or(false);
        if let Some(doc) = self.document_manager.get_document_mut(doc_id) {
            doc.convert_to_directory(new_path.clone());
            doc.set_directory_show_hidden(show_hidden);
            doc.replace_content("", crate::document::ops::ContentKind::Load);
        }
        let job = crate::job_manager::jobs::explorer::DirectoryListJob::new(
            doc_id,
            new_path,
            show_hidden,
        );
        self.spawn_document_job(job);
    }

    fn explorer_target_doc(&self) -> (crate::document::DocumentId, bool) {
        match &self.panel_layout {
            Some(l)
                if l.kind == PanelKind::FileExplorer
                    && self.split_tree.focused_window_id() == l.dir_win_id =>
            {
                (l.dir_doc_id, true)
            }
            _ => (self.active_document_id(), false),
        }
    }

    fn refuse_with_pending_directory_edits(&mut self, doc_id: crate::document::DocumentId) -> bool {
        let pending = self
            .document_manager
            .get_document(doc_id)
            .is_some_and(|doc| !doc.parse_directory_diff().is_empty());
        if pending {
            self.notify_pending_directory_edits();
        }
        pending
    }

    pub(super) fn put_explorer_register(&mut self, before: bool) -> Option<bool> {
        let layout = self.panel_layout.as_ref()?;
        if layout.kind != PanelKind::FileExplorer || layout.dir_doc_id != self.active_document_id()
        {
            return None;
        }
        let cut = self.explorer_register.as_ref()?;
        let doc = self.document_manager.get_document_mut(layout.dir_doc_id)?;
        Some(doc.put_directory_entries(&cut.entries, before))
    }

    fn allow_explorer_navigation(&mut self, doc_id: crate::document::DocumentId) -> bool {
        let Some(doc) = self.document_manager.get_document(doc_id) else {
            return false;
        };
        let diff = doc.parse_directory_diff();
        if diff.is_empty() {
            if let Some(cut) = self
                .explorer_register
                .as_mut()
                .filter(|register| register.is_attached_cut())
            {
                cut.entries.clear();
            }
            return true;
        }
        if let Some(cut) = &mut self.explorer_register {
            if cut.covers(&diff) {
                cut.detached = true;
                return true;
            }
        }
        self.notify_pending_directory_edits();
        false
    }

    fn notify_pending_directory_edits(&mut self) {
        self.notify(
            crate::notification::NotificationType::Warning,
            "Unsaved changes — write with :w first".to_string(),
        );
    }

    pub(super) fn handle_explorer_select(&mut self) {
        let (doc_id, in_panel) = self.explorer_target_doc();
        if in_panel {
            self.handle_explorer_split_select();
            return;
        }
        if self.refuse_with_pending_directory_edits(doc_id) {
            return;
        }

        let (doc_id, line_text, dir_path, entry_info) = {
            let Some(doc) = self.document_manager.get_document(doc_id) else {
                return;
            };
            let cursor = doc.buffer().cursor();
            let line_num = doc.buffer().line_index.get_line_at(cursor);
            let line_bytes = doc.buffer().get_line_bytes(line_num);
            let line_text = String::from_utf8_lossy(&line_bytes).trim_end().to_string();
            let Some(dir_path) = doc.directory_path().cloned() else {
                return;
            };
            let entry_info = doc.annotations.directory_entry_info_at_line(line_num);
            (doc.id, line_text, dir_path, entry_info)
        };

        if line_text == "../" {
            if let Some(parent) = dir_path.parent().map(std::path::Path::to_path_buf) {
                self.reload_directory_buffer(doc_id, parent);
            }
            return;
        }

        if entry_info.is_some() && self.activate_annotation_at_cursor() {
            return;
        }

        let entry_name = line_text.trim_end_matches('/').to_string();
        if entry_name.is_empty() {
            return;
        }
        let target_path = dir_path.join(&entry_name);
        if crate::fs_backend::backend().is_dir(&target_path) {
            self.reload_directory_buffer(doc_id, target_path);
        } else if let Err(e) = self.open_file(Some(target_path.display().to_string()), false) {
            self.notify_error(e);
        } else {
            self.state.clear_command_line();
        }
    }

    pub(super) fn handle_explorer_parent(&mut self) {
        let (doc_id, in_panel) = self.explorer_target_doc();
        if in_panel {
            self.handle_explorer_split_parent();
            return;
        }
        if self.refuse_with_pending_directory_edits(doc_id) {
            return;
        }

        let (doc_id, parent) = {
            let Some(doc) = self
                .document_manager
                .get_document(self.active_document_id())
            else {
                return;
            };
            let Some(path) = doc.directory_path() else {
                return;
            };
            let parent = path.parent().map(std::path::Path::to_path_buf);
            (doc.id, parent)
        };
        if let Some(parent_path) = parent {
            self.reload_directory_buffer(doc_id, parent_path);
        }
    }

    pub(super) fn open_explorer(&mut self, dir: std::path::PathBuf) {
        if let Some(ref layout) = self.panel_layout.clone() {
            self.focus_window_showing(layout.dir_win_id, layout.dir_doc_id);
            return;
        }

        let dir_doc_id = self.document_manager.next_id();
        let dir_doc = match crate::document::Document::new_directory(dir_doc_id, dir.clone()) {
            Ok(d) => d,
            Err(e) => {
                self.notify_error(e);
                return;
            }
        };
        let preview_doc_id = dir_doc_id.next();
        let mut preview_doc = match crate::document::Document::new_directory(
            preview_doc_id,
            std::path::PathBuf::from("[preview]"),
        ) {
            Ok(d) => d,
            Err(e) => {
                self.notify_error(e);
                return;
            }
        };
        preview_doc.set_read_only(true);
        if !self.open_split_panel(
            PanelKind::FileExplorer,
            dir_doc,
            Some(preview_doc),
            PanelSplit::Beside(preview_doc_id),
        ) {
            return;
        }

        let job = crate::job_manager::jobs::explorer::DirectoryListJob::new(dir_doc_id, dir, false);
        self.spawn_document_job(job);
    }

    pub(super) fn close_split_panel(&mut self) {
        self.close_split_panel_with(false);
    }

    fn panel_refuses_close(&mut self) -> bool {
        let Some(layout) = &self.panel_layout else {
            return false;
        };
        let doc = |id| self.document_manager.get_document(id);
        let message = match layout.kind {
            PanelKind::Clipboard
                if [layout.dir_doc_id, layout.preview_doc_id]
                    .into_iter()
                    .any(|id| doc(id).is_some_and(crate::document::Document::is_dirty)) =>
            {
                "Clipboard has unsaved edits; save or undo them before closing"
            }
            PanelKind::FileExplorer
                if doc(layout.dir_doc_id)
                    .is_some_and(|dir| !dir.parse_directory_diff().is_empty()) =>
            {
                "Explorer has unsaved changes; write with :w or discard with :q!"
            }
            _ => return false,
        };
        self.notify(
            crate::notification::NotificationType::Error,
            message.to_string(),
        );
        true
    }

    pub(super) fn close_split_panel_with(&mut self, force: bool) {
        if !force && self.panel_refuses_close() {
            return;
        }
        let Some(layout) = self.panel_layout.take() else {
            return;
        };
        if layout.kind == PanelKind::FileExplorer {
            self.explorer_register = None;
        }

        let (keep, close) = match layout.kind {
            PanelKind::UndoTree | PanelKind::Regions => (layout.preview_win_id, layout.dir_win_id),
            #[cfg(feature = "lsp")]
            PanelKind::LocationList => (layout.preview_win_id, layout.dir_win_id),
            PanelKind::FileExplorer | PanelKind::Clipboard | PanelKind::BufferList => {
                (layout.dir_win_id, layout.preview_win_id)
            }
        };
        self.focus_window_showing(keep, layout.original_doc_id);
        self.close_window(close);
        let _ = self.close_buffer(
            layout.dir_doc_id,
            crate::document::manager::RemovalIntent::Force,
        );
        if matches!(
            layout.kind,
            PanelKind::FileExplorer | PanelKind::Clipboard | PanelKind::UndoTree
        ) {
            let _ = self.close_buffer(
                layout.preview_doc_id,
                crate::document::manager::RemovalIntent::Force,
            );
        }
    }

    pub(super) fn open_messages(&mut self, show_all: bool) {
        let id = self.document_manager.next_id();
        let mut doc = match crate::document::Document::new_messages(id, show_all) {
            Ok(d) => d,
            Err(e) => {
                self.notify_error(e);
                return;
            }
        };

        let log = self.state.notifications.message_log();
        doc.populate_messages_buffer(&log);
        let len = doc.buffer().len();
        let _ = doc.set_cursor(
            len.saturating_sub(1),
            crate::document::ops::CursorCause::Programmatic,
        );

        self.open_buffer(doc, crate::document::manager::Placement::Background);
        if let Err(e) = self.focus_document(id) {
            self.notify_error(e);
            return;
        }

        self.last_notification_generation = self.state.notifications.generation;
    }

    pub(super) fn open_clipboard(&mut self) {
        if let Some(ref layout) = self.panel_layout.clone() {
            if layout.kind == PanelKind::Clipboard {
                self.focus_window_showing(layout.dir_win_id, layout.dir_doc_id);
                return;
            }
        }

        let index_doc_id = self.document_manager.next_id();
        let mut index_doc = match crate::document::Document::new_clipboard(index_doc_id) {
            Ok(d) => d,
            Err(e) => {
                self.notify_error(e);
                return;
            }
        };
        index_doc.populate_clipboard_buffer(self.clipboard_ring.entries());
        let preview_doc_id = index_doc_id.next();
        let preview_doc = crate::document::Document::new_clipboard_preview(preview_doc_id);
        if !self.open_split_panel(
            PanelKind::Clipboard,
            index_doc,
            Some(preview_doc),
            PanelSplit::Beside(preview_doc_id),
        ) {
            return;
        }

        self.update_clipboard_preview();
    }

    pub(super) fn open_buffer_list_panel(&mut self) {
        if let Some(layout) = self.panel_layout.clone() {
            if layout.kind == PanelKind::BufferList {
                self.focus_window_showing(layout.dir_win_id, layout.dir_doc_id);
                self.refresh_buffer_list_panel();
                self.update_buffer_list_preview();
                return;
            }
            self.close_split_panel();
        }

        let dir_doc_id = self.document_manager.next_id();
        let mut dir_doc = match crate::document::Document::new_buffer_list(dir_doc_id) {
            Ok(d) => d,
            Err(e) => {
                self.notify_error(e);
                return;
            }
        };
        let infos = self
            .document_manager
            .get_buffer_list(self.active_document_id());
        dir_doc.populate_buffer_list_buffer(&infos);
        let preview_target = infos.first().map_or(self.active_document_id(), |i| i.id);
        self.open_split_panel(
            PanelKind::BufferList,
            dir_doc,
            None,
            PanelSplit::Beside(preview_target),
        );
    }

    pub(super) fn refresh_buffer_list_panel(&mut self) {
        let Some(layout) = self.panel_layout_of(PanelKind::BufferList) else {
            return;
        };
        self.refresh_buffer_list(layout.dir_doc_id);
    }

    pub(super) fn refresh_buffer_list(&mut self, doc_id: crate::document::DocumentId) {
        let infos = self
            .document_manager
            .get_buffer_list(self.active_document_id());
        let cursor_line = self.document_manager.get_document(doc_id).map_or(0, |d| {
            d.buffer().line_index.get_line_at(d.buffer().cursor())
        });
        if let Some(doc) = self.document_manager.get_document_mut(doc_id) {
            doc.populate_buffer_list_buffer(&infos);
            let target_line = cursor_line.min(infos.len().saturating_sub(1));
            if let Some(start) = doc.buffer().line_index.get_start(target_line) {
                let _ = doc.set_cursor(start, crate::document::ops::CursorCause::Programmatic);
            }
        }
    }

    pub(super) fn update_buffer_list_preview(&mut self) {
        let layout = match &self.panel_layout {
            Some(l)
                if l.kind == PanelKind::BufferList
                    && self.split_tree.focused_window_id() == l.dir_win_id =>
            {
                l.clone()
            }
            _ => return,
        };

        let target_id = {
            let Some(doc) = self.document_manager.get_document(layout.dir_doc_id) else {
                return;
            };
            let cursor = doc.buffer().cursor();
            let line_num = doc.buffer().line_index.get_line_at(cursor);
            match doc
                .buffer_list_entries()
                .and_then(|entries| entries.get(line_num))
            {
                Some(id) => *id,
                None => return,
            }
        };

        if self.document_manager.get_document(target_id).is_none() {
            return;
        }
        let already_showing = self
            .split_tree
            .get_window(layout.preview_win_id)
            .map(|w| w.document_id)
            == Some(target_id);
        if already_showing {
            return;
        }
        self.show_in_window(layout.preview_win_id, target_id);
    }

    pub(super) fn handle_buffer_list_select(&mut self) {
        let layout = match self.panel_layout.clone() {
            Some(l) if l.kind == PanelKind::BufferList => l,
            _ => return,
        };
        let target_id = {
            let Some(doc) = self.document_manager.get_document(layout.dir_doc_id) else {
                return;
            };
            let cursor = doc.buffer().cursor();
            let line_num = doc.buffer().line_index.get_line_at(cursor);
            match doc
                .buffer_list_entries()
                .and_then(|entries| entries.get(line_num))
            {
                Some(id) => *id,
                None => return,
            }
        };
        let target_exists = self.document_manager.get_document(target_id).is_some();
        self.close_split_panel();
        if target_exists {
            let _ = self.focus_document(target_id);
        }
    }

    pub(super) fn update_clipboard_preview(&mut self) {
        let layout = match &self.panel_layout {
            Some(l)
                if l.kind == PanelKind::Clipboard
                    && self.split_tree.focused_window_id() == l.dir_win_id =>
            {
                l.clone()
            }
            _ => return,
        };

        let (entry_text, preview_doc_id) = {
            let Some(doc) = self.document_manager.get_document(layout.dir_doc_id) else {
                return;
            };
            let cursor = doc.buffer().cursor();
            let line_num = doc.buffer().line_index.get_line_at(cursor);
            let idx = doc.clipboard_source_at(line_num);

            let text = idx
                .and_then(|index| doc.clipboard_entry(index))
                .map_or_default(<[crate::character::Character]>::to_vec);

            (text, layout.preview_doc_id)
        };

        if let Some(preview) = self.document_manager.get_document_mut(preview_doc_id) {
            if preview.is_dirty() {
                return;
            }
            preview.convert_to_scratch("[Clipboard:preview]".to_string());
            preview.set_read_only(true);
            preview.replace_content(&entry_text, crate::document::ops::ContentKind::Load);
        }
    }

    pub(super) fn apply_clipboard_diff(
        &mut self,
        doc_id: crate::document::DocumentId,
    ) -> crate::document::runtime::SaveResult {
        use crate::document::runtime::SaveResult;

        if self.panel_layout.as_ref().is_some_and(|layout| {
            layout.kind == PanelKind::Clipboard
                && layout.dir_doc_id == doc_id
                && self
                    .document_manager
                    .get_document(layout.preview_doc_id)
                    .is_some_and(|preview| preview.is_clipboard_entry() && preview.is_dirty())
        }) {
            self.notify(
                crate::notification::NotificationType::Error,
                "Save clipboard entry edits before changing stack order".to_string(),
            );
            return SaveResult::Failed;
        }
        let Some(doc) = self.document_manager.get_document(doc_id) else {
            return SaveResult::Rejected;
        };
        let snapshot_matches = doc
            .clipboard_entries()
            .is_some_and(|entries| entries.iter().eq(self.clipboard_ring.entries().iter()));
        let parsed = doc.parse_clipboard_entries();
        let cursor_line = doc.buffer().line_index.get_line_at(doc.buffer().cursor());
        let capacity = self.clipboard_ring.capacity();
        let Some(entries) = parsed.filter(|entries| snapshot_matches && entries.len() <= capacity)
        else {
            self.notify(
                crate::notification::NotificationType::Error,
                "Clipboard index is invalid, stale, or exceeds capacity; nothing changed"
                    .to_string(),
            );
            return SaveResult::Failed;
        };

        let mut ring = crate::clipboard::ClipboardRing::new();
        ring.set_capacity(capacity);
        for entry in entries.into_iter().rev() {
            ring.push(entry);
        }
        self.clipboard_ring.replace_entries(ring);
        self.registers.revision += 1;
        if let Some(doc) = self.document_manager.get_document_mut(doc_id) {
            doc.populate_clipboard_buffer(self.clipboard_ring.entries());
            let line = cursor_line.min(doc.buffer().get_total_lines().saturating_sub(1));
            let cursor = doc.buffer().line_index.get_start(line).unwrap_or(0);
            let _ = doc.set_cursor(cursor, crate::document::ops::CursorCause::Programmatic);
        }

        self.notify(
            crate::notification::NotificationType::Info,
            format!("{} clipboard entries", self.clipboard_ring.len()),
        );
        SaveResult::Saved
    }

    pub(super) fn open_undotree_split(&mut self) {
        if let Some(ref layout) = self.panel_layout.clone() {
            if layout.kind == PanelKind::UndoTree {
                self.focus_window_showing(layout.dir_win_id, layout.dir_doc_id);
                return;
            }
        }

        let linked_id = self.active_document_id();

        let ut_id = self.document_manager.next_id();
        let mut ut_doc = match crate::document::Document::new_undotree(ut_id, linked_id) {
            Ok(d) => d,
            Err(e) => {
                self.notify_error(e);
                return;
            }
        };
        let preview_id = ut_id.next();
        let Some(linked) = self.document_manager.get_document(linked_id) else {
            return;
        };
        let preview_doc = crate::document::Document::new_undotree_preview(preview_id, linked);
        let (text, seqs, lc) = crate::undotree_view::render_tree_to_text(&linked.history);
        ut_doc.populate_undotree_buffer(&text, seqs, lc);

        self.open_split_panel(
            PanelKind::UndoTree,
            ut_doc,
            Some(preview_doc),
            PanelSplit::Beside(preview_id),
        );
    }

    pub(super) fn panel_layout_of(&self, kind: PanelKind) -> Option<PanelLayout> {
        match &self.panel_layout {
            Some(l) if l.kind == kind => Some(l.clone()),
            _ => None,
        }
    }

    pub(super) fn current_explorer_target_path(&self) -> Option<std::path::PathBuf> {
        let layout = match &self.panel_layout {
            Some(l)
                if l.kind == PanelKind::FileExplorer
                    && self.split_tree.focused_window_id() == l.dir_win_id =>
            {
                l.clone()
            }
            _ => return None,
        };

        let doc = self.document_manager.get_document(layout.dir_doc_id)?;
        let line_num = doc.buffer().line_index.get_line_at(doc.buffer().cursor());
        Some(doc.directory_entry_at_line(line_num)?.path.clone())
    }

    pub(super) fn update_explorer_preview(&mut self) {
        let layout = match &self.panel_layout {
            Some(l)
                if l.kind == PanelKind::FileExplorer
                    && self.split_tree.focused_window_id() == l.dir_win_id =>
            {
                l.clone()
            }
            _ => return,
        };

        let Some(target_path) = self.current_explorer_target_path() else {
            return;
        };
        let preview_doc_id = layout.preview_doc_id;

        let already_showing = self
            .document_manager
            .get_document(preview_doc_id)
            .is_some_and(|doc| {
                doc.directory_path().map_or_else(
                    || doc.path() == Some(target_path.as_path()),
                    |path| path == &target_path,
                )
            });
        if already_showing {
            return;
        }

        if let Some(pending) = &self.scheduler.explorer_preview {
            if pending.path == target_path {
                return;
            }
        }

        if let Some(pending) = self.scheduler.explorer_preview.take() {
            self.job_manager.cancel_job(pending.job_id);
        }

        let job = crate::job_manager::jobs::explorer_preview::ExplorerPreviewJob::new(
            preview_doc_id,
            target_path.clone(),
            false,
        );
        let job_id = self.spawn_document_job(job);
        self.scheduler.explorer_preview = Some(PendingExplorerPreview {
            path: target_path,
            job_id,
        });
    }

    pub(super) fn update_undotree_preview(&mut self) {
        let layout = match &self.panel_layout {
            Some(l)
                if l.kind == PanelKind::UndoTree
                    && self.split_tree.focused_window_id() == l.dir_win_id =>
            {
                l.clone()
            }
            _ => return,
        };

        let seq = {
            let Some(doc) = self.document_manager.get_document(layout.dir_doc_id) else {
                return;
            };
            let cursor = doc.buffer().cursor();
            let line_num = doc.buffer().line_index.get_line_at(cursor);
            match doc
                .undotree_sequences()
                .and_then(|sequences| sequences.get(line_num))
            {
                Some(sequence) => *sequence,
                None => return,
            }
        };

        if let Some(linked_doc) = self
            .document_manager
            .get_document_mut(layout.preview_doc_id)
        {
            linked_doc.render_undo_preview(layout.original_doc_id, seq);
            let _ = linked_doc.set_cursor(0, crate::document::ops::CursorCause::Programmatic);
        }
        self.follow_document_cursor(layout.preview_win_id);
        self.request_frame();
    }

    pub(super) fn handle_explorer_split_select(&mut self) {
        let Some(layout) = self.panel_layout.clone() else {
            return;
        };

        let (line_text, dir_path, entry_info) = {
            let Some(doc) = self.document_manager.get_document(layout.dir_doc_id) else {
                return;
            };
            let cursor = doc.buffer().cursor();
            let line_num = doc.buffer().line_index.get_line_at(cursor);
            let line_bytes = doc.buffer().get_line_bytes(line_num);
            let line_text = String::from_utf8_lossy(&line_bytes).trim_end().to_string();
            let Some(dir_path) = doc.directory_path().cloned() else {
                return;
            };
            let entry_info = doc.annotations.directory_entry_info_at_line(line_num);
            (line_text, dir_path, entry_info)
        };

        let (entry_name, is_dir) = if let Some((name, is_dir)) = entry_info {
            (name, is_dir)
        } else {
            let name = line_text.trim_end_matches('/').to_string();
            let is_dir = std::fs::symlink_metadata(dir_path.join(&name)).is_ok_and(|m| m.is_dir());
            (name, is_dir)
        };
        if entry_name.is_empty() || entry_name == ".." {
            self.handle_explorer_split_parent();
            return;
        }

        let target_path = dir_path.join(&entry_name);

        if is_dir {
            if !self.allow_explorer_navigation(layout.dir_doc_id) {
                return;
            }
            self.reload_directory_buffer(layout.dir_doc_id, target_path);
            self.update_explorer_preview();
        } else {
            if self.refuse_with_pending_directory_edits(layout.dir_doc_id) {
                return;
            }
            self.close_split_panel();
            if let Err(e) = self.open_file(Some(target_path.display().to_string()), false) {
                self.notify_error(e);
            } else {
                self.state.clear_command_line();
            }
        }
    }

    fn handle_explorer_split_parent(&mut self) {
        let Some(layout) = self.panel_layout.clone() else {
            return;
        };

        let (parent_path, child_name) = {
            let Some(doc) = self.document_manager.get_document(layout.dir_doc_id) else {
                return;
            };
            let Some(path) = doc.directory_path() else {
                return;
            };
            let child = path
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_string);
            match path.parent().map(std::path::Path::to_path_buf) {
                Some(parent) => (parent, child),
                None => return,
            }
        };
        if !self.allow_explorer_navigation(layout.dir_doc_id) {
            return;
        }

        self.scheduler.explorer_cursor_entry = child_name;

        self.reload_directory_buffer(layout.dir_doc_id, parent_path);
        self.update_explorer_preview();
    }

    pub(super) fn handle_undotree_select(&mut self) {
        let (linked_doc_id, seq) = {
            let doc_id = self.active_document_id();
            let Some(doc) = self.document_manager.get_document(doc_id) else {
                return;
            };
            let cursor = doc.buffer().cursor();
            let line_num = doc.buffer().line_index.get_line_at(cursor);
            let Some(linked_id) = doc.undotree_linked_doc_id() else {
                return;
            };
            let Some(sequences) = doc.undotree_sequences() else {
                return;
            };
            let seq = sequences.get(line_num).copied().unwrap_or(u64::MAX);
            (linked_id, seq)
        };

        if seq == u64::MAX {
            return;
        }

        if let Some(linked_doc) = self.document_manager.get_document_mut(linked_doc_id) {
            if let Err(error) = linked_doc.goto_seq(seq) {
                self.notify_error(error);
                return;
            }
        }
        self.finish_history_syntax(linked_doc_id);

        self.close_split_panel();
    }

    pub(super) fn handle_undotree_move(&mut self, delta: i64) {
        let doc_id = self.active_document_id();
        let target_line = {
            let Some(doc) = self.document_manager.get_document(doc_id) else {
                return;
            };
            let cursor = doc.buffer().cursor();
            let line_num =
                i64::try_from(doc.buffer().line_index.get_line_at(cursor)).unwrap_or(i64::MAX);
            let total = i64::try_from(doc.buffer().get_total_lines()).unwrap_or(i64::MAX);
            let Some(sequences) = doc.undotree_sequences() else {
                return;
            };
            let mut target = line_num + delta;
            while target >= 0
                && target < total
                && sequences
                    .get(usize::try_from(target).unwrap_or(usize::MAX))
                    .copied()
                    .unwrap_or(u64::MAX)
                    == u64::MAX
            {
                target += delta;
            }
            usize::try_from(target.clamp(0, total - 1)).unwrap_or(0)
        };

        if let Some(doc) = self.document_manager.get_document_mut(doc_id) {
            let pos = doc.buffer().line_index.get_line_start(target_line);
            let _ = doc.set_cursor(pos, crate::document::ops::CursorCause::Programmatic);
        }
        self.update_undotree_preview();
    }

    pub(super) fn handle_explorer_toggle_hidden(&mut self) {
        let dir_doc_id = if let Some(layout) = self.panel_layout.as_ref() {
            if layout.kind == PanelKind::FileExplorer {
                layout.dir_doc_id
            } else {
                return;
            }
        } else {
            match self
                .document_manager
                .get_document(self.active_document_id())
            {
                Some(d) => d.id,
                None => return,
            }
        };

        let Some(doc) = self.document_manager.get_document(dir_doc_id) else {
            return;
        };
        let Some(path) = doc.directory_path().cloned() else {
            return;
        };
        let Some(show_hidden) = doc.directory_show_hidden() else {
            return;
        };

        if self.refuse_with_pending_directory_edits(dir_doc_id) {
            return;
        }

        let new_show_hidden = !show_hidden;

        if let Some(doc) = self.document_manager.get_document_mut(dir_doc_id) {
            doc.set_directory_show_hidden(new_show_hidden);
        }

        let job = crate::job_manager::jobs::explorer::DirectoryListJob::new(
            dir_doc_id,
            path,
            new_show_hidden,
        );
        self.spawn_document_job(job);
    }

    pub(super) fn handle_explorer_refresh(&mut self) {
        let id = match self.panel_layout.as_ref() {
            Some(layout) if layout.kind == PanelKind::FileExplorer => layout.dir_doc_id,
            Some(_) => return,
            None => self.active_document_id(),
        };
        self.refresh_directory(id);
    }

    pub(super) fn refresh_directory(&mut self, id: crate::document::DocumentId) {
        let dir_doc_id = self
            .panel_layout
            .as_ref()
            .filter(|layout| layout.kind == PanelKind::FileExplorer && layout.preview_doc_id == id)
            .map_or(id, |layout| layout.dir_doc_id);
        let Some(doc) = self.document_manager.get_document(dir_doc_id) else {
            return;
        };
        let Some(path) = doc.directory_path().cloned() else {
            return;
        };
        let Some(show_hidden) = doc.directory_show_hidden() else {
            return;
        };

        if self.refuse_with_pending_directory_edits(dir_doc_id) {
            return;
        }

        let job = crate::job_manager::jobs::explorer::DirectoryListJob::new(
            dir_doc_id,
            path,
            show_hidden,
        );
        self.spawn_document_job(job);
    }

    pub(super) fn handle_undotree_refresh(&mut self) {
        if let Some(layout) = self.panel_layout_of(PanelKind::UndoTree) {
            self.refresh_undotree(layout.dir_doc_id);
        }
    }

    pub(super) fn refresh_undotree(&mut self, id: crate::document::DocumentId) {
        let Some(linked) = self
            .document_manager
            .get_document(id)
            .and_then(crate::document::Document::undotree_linked_doc_id)
            .and_then(|linked| self.document_manager.get_document(linked))
        else {
            return;
        };
        self.spawn_document_job(crate::job_manager::jobs::undotree::UndoTreeRenderJob::new(
            id,
            linked.history.clone(),
        ));
    }

    pub(super) fn apply_directory_diff(
        &mut self,
        doc_id: crate::document::DocumentId,
        force: bool,
    ) -> crate::document::runtime::SaveResult {
        use crate::document::runtime::SaveResult;
        let (dir_doc_id, dir_path, dir_show_hidden, diff) = {
            let Some(doc) = self.document_manager.get_document(doc_id) else {
                return SaveResult::Rejected;
            };
            let Some(path) = doc.directory_path().cloned() else {
                return SaveResult::Rejected;
            };
            let Some(show_hidden) = doc.directory_show_hidden() else {
                return SaveResult::Rejected;
            };
            (doc.id, path, show_hidden, doc.parse_directory_diff())
        };

        if diff.is_empty() {
            return SaveResult::Saved;
        }

        if !force {
            let fs = crate::fs_backend::backend();
            let populated: Vec<String> = diff
                .deletes
                .iter()
                .filter(|path| {
                    fs.is_dir(path)
                        && fs
                            .list_children(path)
                            .is_ok_and(|children| !children.is_empty())
                })
                .map(|path| format!("{}/", path.file_name().unwrap_or_default().display()))
                .collect();
            if !populated.is_empty() {
                self.notify(
                    crate::notification::NotificationType::Warning,
                    format!(
                        "Deleting {} removes everything inside; write with :w! to confirm",
                        populated.join(", ")
                    ),
                );
                return SaveResult::Failed;
            }
        }

        let outcome = apply_directory_diff_to_fs(&dir_path, &diff);
        let result = if outcome.errors.is_empty() {
            SaveResult::Saved
        } else {
            SaveResult::Failed
        };

        for err in outcome.errors {
            self.notify(crate::notification::NotificationType::Error, err);
        }
        if let Some(cut) = &mut self.explorer_register {
            cut.entries.retain(|entry| {
                !outcome.applied.deletes.contains(&entry.source)
                    && !outcome
                        .applied
                        .transfers
                        .iter()
                        .any(|done| done.kind == TransferKind::Move && done.source == entry.source)
                    && !outcome
                        .applied
                        .renames
                        .iter()
                        .any(|(old, _)| *old == entry.source)
            });
        }
        if let Some(doc) = self.document_manager.get_document_mut(dir_doc_id) {
            doc.record_directory_applied(outcome.applied);
        }

        let reload = crate::job_manager::jobs::explorer::DirectoryListJob::new(
            dir_doc_id,
            dir_path,
            dir_show_hidden,
        );
        self.spawn_document_job(reload);
        result
    }
}

const RENAME_TMP_PREFIX: &str = ".rift-rename-";

fn rename_error(old: &std::path::Path, msg: &str) -> String {
    format!(
        "rename {}: {msg}",
        old.file_name().unwrap_or_default().display()
    )
}

fn is_same_entry(
    fs: &dyn crate::fs_backend::FileSystem,
    a: &std::path::Path,
    b: &std::path::Path,
) -> bool {
    a.parent() == b.parent() && fs.canonicalize(a) == fs.canonicalize(b)
}

fn transfer_target(
    dir: &std::path::Path,
    entry: &DirectoryTransfer,
) -> Result<std::path::PathBuf, String> {
    let name = std::path::Path::new(&entry.name);
    let mut parts = name.components();
    if matches!(parts.next(), Some(std::path::Component::Normal(_))) && parts.next().is_none() {
        Ok(dir.join(name))
    } else {
        Err(format!(
            "{}: use a single name in the destination folder",
            entry.name
        ))
    }
}

fn plan_renames(
    fs: &dyn crate::fs_backend::FileSystem,
    dir_path: &std::path::Path,
    diff: &DirectoryDiff,
    errors: &mut Vec<String>,
) -> Vec<(std::path::PathBuf, std::path::PathBuf)> {
    let mut targeted = std::collections::HashSet::new();
    let mut plan = Vec::new();

    let destinations = diff
        .renames
        .iter()
        .map(|(old, name)| Ok((old, old.parent().unwrap_or(dir_path).join(name))))
        .chain(
            diff.transfers
                .iter()
                .filter(|entry| entry.kind == TransferKind::Move)
                .map(|entry| {
                    transfer_target(dir_path, entry).map(|target| (&entry.source, target))
                }),
        );
    for destination in destinations {
        let (old_path, new_path) = match destination {
            Ok(paths) => paths,
            Err(error) => {
                errors.push(error);
                continue;
            }
        };
        if fs.is_dir(old_path) {
            let old_canonical = fs.canonicalize(old_path);
            let new_parent_raw = new_path.parent().unwrap_or(&new_path);
            let new_canonical = fs.canonicalize(new_parent_raw);
            if new_canonical.starts_with(&old_canonical) {
                errors.push(rename_error(old_path, "destination is inside the source"));
                continue;
            }
        }

        if !targeted.insert(new_path.clone()) {
            errors.push(rename_error(old_path, "another rename has the same name"));
            continue;
        }
        plan.push((old_path.clone(), new_path));
    }

    loop {
        let sources: std::collections::HashSet<std::path::PathBuf> =
            plan.iter().map(|(old, _)| old.clone()).collect();
        let before = plan.len();

        plan.retain(|(old, new)| {
            let blocked = std::fs::symlink_metadata(new).is_ok()
                && !sources.contains(new)
                && !is_same_entry(fs, old, new);
            if blocked {
                errors.push(rename_error(old, "destination already exists"));
            }
            !blocked
        });

        if plan.len() == before {
            return plan;
        }
    }
}

fn tmp_path(fs: &dyn crate::fs_backend::FileSystem, near: &std::path::Path) -> std::path::PathBuf {
    let parent = near.parent().unwrap_or_else(|| std::path::Path::new("."));
    let mut n = 0u32;
    loop {
        let candidate = parent.join(format!("{RENAME_TMP_PREFIX}{n}"));
        if !fs.path_exists(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

fn run_renames(
    fs: &dyn crate::fs_backend::FileSystem,
    plan: Vec<(std::path::PathBuf, std::path::PathBuf)>,
    errors: &mut Vec<String>,
) -> Vec<std::path::PathBuf> {
    let destinations: std::collections::HashSet<std::path::PathBuf> =
        plan.iter().map(|(_, new)| new.clone()).collect();
    let mut staged = Vec::new();
    let mut renamed = Vec::new();

    for (old, new) in plan {
        if !destinations.contains(&old) {
            staged.push((old.clone(), old, new));
            continue;
        }

        let tmp = tmp_path(fs, &old);
        match fs.rename(&old, &tmp) {
            Ok(()) => staged.push((tmp, old, new)),
            Err(e) => errors.push(rename_error(&old, &e.message)),
        }
    }

    for (src, old, new) in staged {
        let result = if std::fs::symlink_metadata(&new).is_ok() && !is_same_entry(fs, &src, &new) {
            Err("destination already exists".to_string())
        } else {
            fs.rename(&src, &new).map_err(|e| e.message)
        };
        let Err(msg) = result else {
            renamed.push(old);
            continue;
        };

        errors.push(rename_error(&old, &msg));
        if src == old {
            continue;
        }
        if let Err(e) = fs.rename(&src, &old) {
            errors.push(rename_error(
                &old,
                &format!("could not restore from {}: {}", src.display(), e.message),
            ));
        }
    }
    renamed
}

struct DirectoryApply {
    errors: Vec<String>,
    applied: crate::document::DirectoryDiff,
}

fn apply_directory_diff_to_fs(
    dir_path: &std::path::Path,
    diff: &crate::document::DirectoryDiff,
) -> DirectoryApply {
    let fs = crate::fs_backend::backend();
    let mut errors: Vec<String> = Vec::new();
    let mut applied = crate::document::DirectoryDiff::default();

    for entry in diff
        .transfers
        .iter()
        .filter(|entry| entry.kind == TransferKind::Copy)
    {
        let result = transfer_target(dir_path, entry).and_then(|target| {
            fs.copy_new(&entry.source, &target)
                .map_err(|error| error.message)
        });
        match result {
            Ok(()) => applied.transfers.push(entry.clone()),
            Err(error) => errors.push(format!("copy {}: {error}", entry.name)),
        }
    }

    let plan = plan_renames(fs, dir_path, diff, &mut errors);
    let renamed = run_renames(fs, plan, &mut errors);
    applied.renames = diff
        .renames
        .iter()
        .filter(|(old, _)| renamed.contains(old))
        .cloned()
        .collect();
    applied.transfers.extend(
        diff.transfers
            .iter()
            .filter(|entry| entry.kind == TransferKind::Move && renamed.contains(&entry.source))
            .cloned(),
    );

    for path in &diff.deletes {
        match fs.delete_recursive(path) {
            Ok(()) => applied.deletes.push(path.clone()),
            Err(e) => errors.push(format!(
                "delete {}: {}",
                path.file_name().unwrap_or_default().display(),
                e.message
            )),
        }
    }

    for name in &diff.creates {
        let is_dir = name.ends_with('/');
        let clean_name = name.trim_end_matches('/');
        if std::path::Path::new(clean_name)
            .components()
            .any(|c| c == std::path::Component::ParentDir)
        {
            errors.push(format!("create {clean_name:?}: path traversal not allowed"));
            continue;
        }
        let new_path = dir_path.join(clean_name);
        let result = if is_dir {
            fs.create_dir(&new_path)
        } else {
            fs.create_file(&new_path)
        };
        match result {
            Ok(()) => applied.creates.push(name.clone()),
            Err(e) => errors.push(format!(
                "create {}: {}",
                new_path.file_name().unwrap_or_default().display(),
                e.message
            )),
        }
    }

    DirectoryApply { errors, applied }
}

#[cfg(test)]
#[path = "explorer_tests.rs"]
mod explorer_tests;
