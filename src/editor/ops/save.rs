#[cfg(feature = "plugins")]
use super::super::scheduler::HeldSave;
use super::super::scheduler::{FileSaveRequest, QueuedFileSave, SaveQuit};
use super::super::Editor;
#[cfg(feature = "plugins")]
use crate::document::runtime::BufferKindId;
use crate::document::runtime::{DocumentHandle, SaveDispatch, SaveResult};
use crate::document::DocumentId;
use crate::error::{ErrorType, RiftError};
use crate::job_manager::jobs::file_operations::{FileSaveJob, FileSaveResult};
use crate::job_manager::{AsyncOpDomain, AsyncToken};
use crate::notification::NotificationType;
#[cfg(feature = "plugins")]
use crate::plugin::events::{EventPayload, SaveDecision, SaveRequestId};
use crate::term::TerminalBackend;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Copy)]
pub(crate) enum SaveOutcome {
    Queued,
    Saved,
    NotSaved,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SaveKind {
    File,
    Special,
}

impl<T: TerminalBackend> Editor<T> {
    pub(crate) fn save_buffer(
        &mut self,
        buf: DocumentId,
        target: Option<PathBuf>,
        force: bool,
    ) -> SaveOutcome {
        self.save_buffer_with_quit(buf, target, force, true, None)
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn save_buffer_with_options(
        &mut self,
        buf: DocumentId,
        target: Option<PathBuf>,
        force: bool,
        no_hooks: bool,
    ) -> SaveOutcome {
        self.save_buffer_with_quit(buf, target, force, !no_hooks, None)
    }

    fn save_buffer_with_quit(
        &mut self,
        buf: DocumentId,
        target: Option<PathBuf>,
        force: bool,
        run_hooks: bool,
        mut quit: Option<SaveQuit>,
    ) -> SaveOutcome {
        let target = target.map(|path| crate::fs_backend::backend().canonicalize(&path));
        let result = self.start_save(buf, target, force, run_hooks, &mut quit);
        self.state.clear_command_line();
        if let Some(quit) = quit {
            self.finish_save_quit(result, &quit);
        }
        result
    }

    fn start_save(
        &mut self,
        buf: DocumentId,
        target: Option<PathBuf>,
        force: bool,
        run_hooks: bool,
        quit: &mut Option<SaveQuit>,
    ) -> SaveOutcome {
        #[cfg(feature = "plugins")]
        if run_hooks && self.scheduler.save_pre_in_progress.contains(&buf) {
            return SaveOutcome::NotSaved;
        }
        let Some(doc) = self.document_manager.get_document_mut(buf) else {
            return SaveOutcome::NotSaved;
        };
        let handle = doc.handle();
        let dispatch = doc.descriptor().save_dispatch;
        if dispatch == SaveDispatch::Disabled {
            return SaveOutcome::NotSaved;
        }
        if dispatch != SaveDispatch::Reject {
            doc.commit_pending_ghost();
        }
        let path = target.or_else(|| doc.path().map(Path::to_path_buf));
        #[cfg(feature = "plugins")]
        {
            let kind = doc.buffer_kind_id();
            self.scheduler.held_saves.remove(&buf);
            if run_hooks && self.wants_event("BufSavePre") {
                return self.save_after_hooks(handle, kind, path, force, quit);
            }
        }
        self.write_save(handle, dispatch, path, force, run_hooks, quit)
    }

    #[cfg(feature = "plugins")]
    fn save_after_hooks(
        &mut self,
        handle: DocumentHandle,
        kind: BufferKindId,
        path: Option<PathBuf>,
        force: bool,
        quit: &mut Option<SaveQuit>,
    ) -> SaveOutcome {
        let buf = handle.doc_id();
        self.scheduler.save_pre_in_progress.insert(buf);
        let decision = self.raise_save_pre(buf, path.clone());
        self.scheduler.save_pre_in_progress.remove(&buf);
        let Some(doc) = self.document_manager.get_document_by_handle(handle) else {
            self.notify_error(RiftError::new(
                ErrorType::Io,
                "SAVE_TARGET_CLOSED",
                "Buffer was closed by a plugin hook before it could be saved",
            ));
            return SaveOutcome::NotSaved;
        };
        if !doc.matches_kind(kind) {
            return SaveOutcome::NotSaved;
        }
        let (path, hold) = match decision {
            SaveDecision::Proceed => (path, None),
            SaveDecision::Cancel(reason) => {
                if let Some(reason) = reason {
                    self.notify_error(RiftError::new(
                        ErrorType::Execution,
                        "SAVE_CANCELLED",
                        reason,
                    ));
                }
                return SaveOutcome::NotSaved;
            }
            SaveDecision::Hold(hold) => (path, Some(hold)),
            SaveDecision::Redirect { path, hold } => {
                let path = crate::fs_backend::backend().canonicalize(&path);
                if let Some(quit) = quit {
                    quit.message = Some(format!("Saving {} and quitting...", path.display()));
                }
                (Some(path), hold)
            }
        };
        if let Some(hold) = hold {
            if !self.exit_requested() && hold.activate() {
                self.scheduler.held_saves.insert(
                    buf,
                    HeldSave {
                        hold,
                        handle,
                        kind,
                        source_path: doc.path().map(Path::to_path_buf),
                        path,
                        force,
                        quit: quit.take(),
                        expires_at: crate::time::Instant::now()
                            + std::time::Duration::from_millis(
                                self.state.settings.hold_timeout_ms(),
                            ),
                    },
                );
            }
            return SaveOutcome::NotSaved;
        }
        let dispatch = doc.descriptor().save_dispatch;
        self.write_save(handle, dispatch, path, force, true, quit)
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn resume_save(&mut self, request: &SaveRequestId) {
        let buf = request.buf;
        if self
            .scheduler
            .held_saves
            .get(&buf)
            .is_none_or(|save| !save.hold.matches_resume(request))
        {
            return;
        }
        self.run_held_save(buf);
    }

    #[cfg(feature = "plugins")]
    pub(in crate::editor) fn expire_held_saves(&mut self, now: crate::time::Instant) -> bool {
        let due: Vec<DocumentId> = self
            .scheduler
            .held_saves
            .iter()
            .filter(|(_, save)| save.expires_at <= now)
            .map(|(buf, _)| *buf)
            .collect();
        let mut resumed = false;
        for buf in due {
            if self
                .scheduler
                .held_saves
                .get(&buf)
                .is_some_and(|save| save.hold.expire())
            {
                self.notify(
                    NotificationType::Warning,
                    "save hold timed out; saving without waiting for the plugin".to_string(),
                );
                self.run_held_save(buf);
                resumed = true;
            }
        }
        resumed
    }

    #[cfg(feature = "plugins")]
    fn run_held_save(&mut self, buf: DocumentId) {
        let Some(save) = self.scheduler.held_saves.remove(&buf) else {
            return;
        };
        if self.exit_requested() {
            return;
        }
        let Some(doc) = self
            .document_manager
            .get_document_by_handle_mut(save.handle)
        else {
            return;
        };
        if !doc.matches_kind(save.kind) || doc.path() != save.source_path.as_deref() {
            return;
        }
        let dispatch = doc.descriptor().save_dispatch;
        doc.commit_pending_ghost();

        let mut quit = save.quit.filter(|quit| {
            let current = self.active_document_id() == buf
                && self.split_tree.focused_window_id() == quit.window;
            if !current {
                self.notify_save_quit_aborted();
            }
            current
        });
        let result = self.write_save(
            save.handle,
            dispatch,
            save.path,
            save.force,
            true,
            &mut quit,
        );
        if let Some(quit) = quit {
            self.finish_save_quit(result, &quit);
        }
    }

    fn write_save(
        &mut self,
        handle: DocumentHandle,
        dispatch: SaveDispatch,
        path: Option<PathBuf>,
        force: bool,
        run_hooks: bool,
        quit: &mut Option<SaveQuit>,
    ) -> SaveOutcome {
        let buf = handle.doc_id();
        let Some(doc) = self.document_manager.get_document_by_handle_mut(handle) else {
            return SaveOutcome::NotSaved;
        };
        if dispatch == SaveDispatch::Reject {
            let message = format!("{} buffer cannot be saved", doc.display_name());
            self.notify_error(RiftError::new(ErrorType::Io, "CANT_SAVE", message));
            return SaveOutcome::NotSaved;
        }
        let overwrite = force || path.as_deref() == doc.path();
        if !overwrite
            && path
                .as_deref()
                .is_some_and(|path| crate::fs_backend::backend().path_exists(path))
        {
            self.notify_error(RiftError::new(
                ErrorType::Execution,
                crate::constants::errors::FILE_EXISTS,
                crate::constants::errors::MSG_FILE_EXISTS,
            ));
            return SaveOutcome::NotSaved;
        }
        let path = match (dispatch, path) {
            (SaveDispatch::File, Some(path)) => {
                doc.checkpoint_edit_session();
                let request = FileSaveRequest {
                    handle,
                    kind: doc.buffer_kind_id(),
                    destination: save_destination(&path),
                    run_hooks,
                    quit: None,
                    detached_history: None,
                };
                let job = FileSaveJob::new(
                    buf,
                    doc.buffer().line_index.table.clone(),
                    path,
                    doc.options().line_ending(),
                    doc.options().has_bom(),
                    doc.history.current_seq(),
                    overwrite,
                );
                self.enqueue_file_save(job, request, quit.take());
                return SaveOutcome::Queued;
            }
            (SaveDispatch::File, None) => {
                self.notify_error(RiftError::new(ErrorType::Io, "NO_FILENAME", "No file name"));
                return SaveOutcome::NotSaved;
            }
            (_, path) => path,
        };
        let renamed = path.as_deref() != doc.path();
        let previous_path = if renamed {
            doc.replace_path(path.clone())
        } else {
            None
        };
        if self.save_special_buffer(handle, force) != SaveResult::Saved {
            if let Some(doc) = self
                .document_manager
                .get_document_by_handle_mut(handle)
                .filter(|doc| renamed && doc.path() == path.as_deref())
            {
                doc.replace_path(previous_path);
            }
            return SaveOutcome::NotSaved;
        }
        self.deliver_save_post(buf, path, false, run_hooks);
        SaveOutcome::Saved
    }

    fn enqueue_file_save(
        &mut self,
        job: FileSaveJob,
        mut request: FileSaveRequest,
        quit: Option<SaveQuit>,
    ) {
        let mut superseded_quit = false;
        for existing in self.scheduler.running_file_saves.values_mut().chain(
            self.scheduler
                .queued_file_saves
                .iter_mut()
                .map(|save| &mut save.request),
        ) {
            if existing.handle == request.handle {
                superseded_quit |= existing.quit.take().is_some();
            }
        }
        if superseded_quit {
            self.notify_save_quit_aborted();
        }
        if let Some(quit) = quit {
            request.quit = Some(quit.window);
            if let Some(message) = quit.message {
                self.notify(NotificationType::Info, message);
            }
        }
        self.scheduler
            .queued_file_saves
            .push_back(QueuedFileSave { job, request });
        self.start_queued_file_saves();
    }

    fn start_queued_file_saves(&mut self) {
        let mut index = 0;
        while let Some(save) = self.scheduler.queued_file_saves.get(index) {
            let request = &save.request;
            if self
                .scheduler
                .running_file_saves
                .values()
                .chain(
                    self.scheduler
                        .queued_file_saves
                        .iter()
                        .take(index)
                        .map(|save| &save.request),
                )
                .any(|other| request.conflicts_with(other))
            {
                index += 1;
                continue;
            }
            let Some(save) = self.scheduler.queued_file_saves.remove(index) else {
                break;
            };
            let request = save.request;
            if self
                .document_manager
                .get_document_by_handle(request.handle)
                .is_none_or(|doc| !doc.matches_kind(request.kind))
            {
                if request.quit.is_some() {
                    self.notify_save_quit_aborted();
                }
                continue;
            }
            self.job_manager
                .register_document_handle(request.handle, request.kind);
            let id = self.job_manager.spawn(save.job);
            self.scheduler.running_file_saves.insert(id, request);
        }
    }

    pub(in crate::editor) fn settle_file_save(&mut self, job: usize) {
        if let Some(save) = self.scheduler.running_file_saves.remove(&job) {
            if save.quit.is_some() {
                self.notify(
                    NotificationType::Warning,
                    "Quit aborted: save did not complete",
                );
            }
            self.start_queued_file_saves();
        }
    }

    pub(in crate::editor) fn preserve_file_save_history(&mut self, handle: DocumentHandle) {
        let mut saves = self
            .scheduler
            .running_file_saves
            .values_mut()
            .chain(
                self.scheduler
                    .queued_file_saves
                    .iter_mut()
                    .map(|save| &mut save.request),
            )
            .filter(|save| save.handle == handle && save.detached_history.is_none())
            .peekable();
        if saves.peek().is_none() {
            return;
        }
        if let Some(doc) = self.document_manager.get_document_by_handle_mut(handle) {
            let history = Arc::new(std::mem::take(&mut doc.history));
            for save in saves {
                save.detached_history = Some(Arc::clone(&history));
            }
        }
    }

    pub(in crate::editor) fn finish_file_save(
        &mut self,
        job: usize,
        token: Option<AsyncToken>,
        result: FileSaveResult,
    ) {
        let Some(save) = self.scheduler.running_file_saves.get(&job) else {
            return;
        };
        if !self.job_manager.is_job_running(job)
            || token != self.job_manager.job_token(job)
            || !token.is_some_and(|token| {
                token.handle == save.handle
                    && token.expected_kind == save.kind
                    && token.domain == AsyncOpDomain::FileSave
                    && token.doc_id() == result.document_id
            })
        {
            return;
        }
        let handle = save.handle;
        let run_hooks = save.run_hooks;
        let Some(doc) = self.document_manager.get_document_by_handle_mut(handle) else {
            return;
        };
        let live = save.detached_history.is_none()
            && doc.matches_kind(save.kind)
            && doc.history.nodes.contains_key(&result.saved_seq);
        #[cfg(feature = "plugins")]
        let mut renamed = None;
        if live {
            #[cfg(feature = "plugins")]
            let old = doc.path().map(|p| p.to_string_lossy().into_owned());
            doc.mark_as_saved(result.saved_seq);
            doc.set_path(&result.path);
            #[cfg(feature = "plugins")]
            if let Some(new) = doc.path().map(|p| p.to_string_lossy().into_owned()) {
                if old.as_deref() != Some(new.as_str()) {
                    renamed = Some((doc.id, old, new));
                }
            }
        }
        if let Some(history) = &save.detached_history {
            let path = crate::fs_backend::backend().canonicalize(&result.path);
            self.persist_undo_after_save(&path, history, result.saved_seq, result.content_hash);
        } else if live {
            let Some(doc) = self.document_manager.get_document_by_handle(handle) else {
                return;
            };
            self.persist_undo_after_save(
                doc.path().unwrap_or(&result.path),
                &doc.history,
                result.saved_seq,
                result.content_hash,
            );
            self.save_file_marks(result.document_id);
        }
        self.notify(
            NotificationType::Success,
            format!("Written to {}", result.path.display()),
        );
        self.deliver_save_post(result.document_id, Some(result.path), true, run_hooks);
        #[cfg(feature = "plugins")]
        if let Some((buf, old, new)) = renamed {
            self.raise(crate::plugin::events::EventPayload::BufRename { buf, old, new });
        }
        if let Some(save) = self.scheduler.running_file_saves.get_mut(&job) {
            if let Some(window) = save.quit.take() {
                if live
                    && !self
                        .scheduler
                        .queued_file_saves
                        .iter()
                        .any(|pending| pending.request.destination == save.destination)
                {
                    self.quit_after_completed_save(handle, window, SaveKind::File);
                } else {
                    self.notify_save_quit_aborted();
                }
            }
        }
        self.request_frame();
    }

    fn deliver_save_post(
        &mut self,
        buf: DocumentId,
        path: Option<PathBuf>,
        file: bool,
        run_hooks: bool,
    ) {
        #[cfg(feature = "plugins")]
        let path = {
            self.deliver_buffer_open(buf);
            if run_hooks {
                let (event_path, lsp_path) = if cfg!(feature = "lsp") && file {
                    (path.clone(), path)
                } else {
                    (path, None)
                };
                self.raise(EventPayload::BufSavePost {
                    buf,
                    path: event_path,
                });
                lsp_path
            } else {
                path
            }
        };
        #[cfg(feature = "lsp")]
        if file {
            if let Some(path) = path {
                self.lsp_manager.did_save(&path, None);
            }
        }
        #[cfg(not(feature = "lsp"))]
        let _ = (path, file);
        #[cfg(not(feature = "plugins"))]
        let _ = (buf, run_hooks);
    }

    fn save_special_buffer(&mut self, handle: DocumentHandle, force: bool) -> SaveResult {
        let Some(doc) = self.document_manager.get_document_by_handle(handle) else {
            return SaveResult::Rejected;
        };
        match doc.descriptor().save_dispatch {
            #[cfg(feature = "plugins")]
            SaveDispatch::Lua => {
                let descriptor = std::sync::Arc::clone(&doc.kind.descriptor);
                let saved = self.call_plugins(|editor| {
                    editor
                        .plugin_host
                        .invoke_buffer_save(handle.doc_id(), descriptor.name())
                });
                if saved {
                    SaveResult::Saved
                } else {
                    SaveResult::Failed
                }
            }
            SaveDispatch::Directory => self.apply_directory_diff(handle.doc_id(), force),
            SaveDispatch::Clipboard => self.apply_clipboard_diff(handle.doc_id()),
            SaveDispatch::ClipboardEntry => self.apply_clipboard_entry_save(handle.doc_id()),
            SaveDispatch::Registers => self.save_registers(handle.doc_id()),
            SaveDispatch::GitCommitMessage => self.apply_git_commit_message(handle.doc_id()),
            SaveDispatch::GitRebaseTodo => self.apply_git_rebase_todo(handle.doc_id()),
            SaveDispatch::Disabled | SaveDispatch::Reject | SaveDispatch::File => {
                SaveResult::Rejected
            }
        }
    }

    pub(crate) fn save_and_quit(&mut self, target: Option<PathBuf>, force: bool) {
        let Some(doc) = self
            .document_manager
            .get_document(self.active_document_id())
        else {
            self.state.clear_command_line();
            return;
        };
        let handle = doc.handle();
        let message = target
            .as_deref()
            .or_else(|| doc.path())
            .map(|path| format!("Saving {} and quitting...", path.display()));
        let quit = SaveQuit {
            handle,
            window: self.split_tree.focused_window_id(),
            message,
        };
        self.save_buffer_with_quit(handle.doc_id(), target, force, true, Some(quit));
    }

    fn finish_save_quit(&mut self, outcome: SaveOutcome, quit: &SaveQuit) {
        if matches!(outcome, SaveOutcome::Saved) {
            self.quit_after_completed_save(quit.handle, quit.window, SaveKind::Special);
        }
    }

    fn notify_save_quit_aborted(&mut self) {
        self.notify(
            NotificationType::Warning,
            "Quit aborted: buffer changed during save",
        );
    }

    fn quit_after_completed_save(
        &mut self,
        handle: DocumentHandle,
        window: crate::split::window::WindowId,
        kind: SaveKind,
    ) {
        let doc = self.document_manager.get_document_by_handle(handle);
        if self.split_tree.focused_window_id() == window
            && self.active_document_id() == handle.doc_id()
            && (kind == SaveKind::Special
                || doc.is_some_and(|doc| !doc.is_dirty() && !doc.has_pending_edits()))
        {
            self.quit(super::quit::QuitRequest::Close { force: false });
        } else if kind == SaveKind::Special && doc.is_none() {
            self.quit(super::quit::QuitRequest::IfAlone);
        } else {
            self.notify_save_quit_aborted();
        }
    }
}

fn save_destination(path: &Path) -> PathBuf {
    let canonical = path
        .parent()
        .and_then(|parent| std::fs::canonicalize(parent).ok())
        .zip(path.file_name())
        .map(|(parent, name)| parent.join(name));
    let destination = canonical.as_deref().unwrap_or(path);
    if cfg!(windows) {
        PathBuf::from(destination.to_string_lossy().to_lowercase())
    } else {
        canonical.unwrap_or_else(|| path.to_path_buf())
    }
}
