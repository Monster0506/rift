use super::Editor;
use crate::document::DocumentId;
use crate::job_manager::jobs::git::{GitGutterDiffJob, GutterSource};
use crate::term::TerminalBackend;
use std::sync::Arc;

pub(super) struct GutterState {
    revision: u64,
    source: Arc<GutterSource>,
}

impl<T: TerminalBackend> Editor<T> {
    /// Called once per tick. Notices the active document's buffer revision changing (arms the debounce) and fires an elapsed deadline (spawns `GitGutterDiffJob`).
    pub(super) fn poll_git_gutter_diff(&mut self) {
        let doc_id = self.active_document_id();
        let Some(doc) = self.document_manager.get_document(doc_id) else {
            return;
        };
        let Some(path) = doc
            .path()
            .filter(|_| doc.buffer_kind_id() == crate::document::runtime::BufferKindId::FILE)
        else {
            self.clear_git_gutter_state(doc_id);
            return;
        };
        let revision = doc.buffer().revision();
        let now = crate::time::Instant::now();
        let state = self.git_gutters.entry(doc_id).or_insert_with(|| {
            self.scheduler.git_gutter_diff.arm(doc_id, now);
            GutterState {
                revision,
                source: Arc::new(GutterSource::new(path)),
            }
        });
        if state.source.path != path {
            state.source = Arc::new(GutterSource::new(path));
            self.scheduler.git_gutter_diff.arm(doc_id, now);
        }
        if state.revision != revision {
            state.revision = revision;
            if !state.source.outside_repo() {
                self.scheduler.git_gutter_diff.arm(doc_id, now);
            }
        }
        if !self.scheduler.git_gutter_diff.is_due(doc_id, now) {
            return;
        }
        if let Some(job_id) = self.scheduler.git_gutter_diff.cancel(doc_id) {
            self.job_manager.cancel_job(job_id);
        }
        if state.source.outside_repo() {
            return;
        }
        // Snapshot the shared rope. Discovery and conversion to text belong
        // on the worker, not on the thread that handles the next key.
        let job = GitGutterDiffJob::new(
            doc_id,
            revision,
            Arc::clone(&state.source),
            doc.buffer().line_index.table.clone(),
        );
        let job_id = self.spawn_document_job(job);
        self.scheduler.git_gutter_diff.start(doc_id, job_id);
    }

    /// Drop cached gutter-diff state for a closed document.
    pub(super) fn clear_git_gutter_state(&mut self, doc_id: DocumentId) {
        self.git_gutters.remove(&doc_id);
        if let Some(job_id) = self.scheduler.git_gutter_diff.cancel(doc_id) {
            self.job_manager.cancel_job(job_id);
        }
    }
}

/// Live gutter-diff signs for `doc`, mapped to line-number foreground colors for `DrawContext::git_gutter_colors`. Empty for anything but a `File` buffer with signs currently recorded.
pub(super) fn git_gutter_render_colors(
    doc: &crate::document::Document,
) -> Vec<(usize, crate::color::Color)> {
    use crate::color::Color;
    use crate::git::diff::GutterSignKind;

    doc.annotations
        .git_gutter_signs()
        .into_iter()
        .map(|(line, kind)| {
            let color = match kind {
                GutterSignKind::Add => Color::Green,
                GutterSignKind::Change => Color::Yellow,
                GutterSignKind::Delete => Color::Red,
            };
            (line, color)
        })
        .collect()
}
