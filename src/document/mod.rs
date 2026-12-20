pub(crate) mod buffer;
pub(crate) mod clipboard;
pub(crate) mod definitions;
pub(crate) mod factories;
mod ghost;
pub(crate) use ghost::GhostPreview;
pub(crate) mod kind;
pub(crate) use crate::editor::ops::buffers::manager;
pub(crate) mod ops;
mod persistence;
mod populate;
mod registers;
pub(crate) mod runtime;
mod search;
mod selection_render;
pub(crate) mod syntax_sync;

use crate::annotations::AnnotationStore;
#[cfg(feature = "lsp")]
use crate::buffer::api::BufferView;
use crate::buffer::TextBuffer;
use crate::document::kind::BufferKind;
use crate::document::runtime::{
    BufferKindId, BufferPolicies, ClipboardEntryState, DirectoryState, DocumentHandle, FileState,
    GhostCutPolicy, ImageViewState, KeyFallback, KindDescriptor, ReadOnlyPolicy, RegionsState,
    ScratchState, StateSlot, TextProjection, UndoFileViewState, BUFFER_LIST_STATE_KEY,
    CLIPBOARD_ENTRY_STATE_KEY, CLIPBOARD_STATE_KEY, DIRECTORY_STATE_KEY, FILE_STATE_KEY,
    GIT_BLAME_STATE_KEY, GIT_COMMIT_MESSAGE_STATE_KEY, GIT_LOG_STATE_KEY, GIT_OUTPUT_STATE_KEY,
    GIT_REBASE_TODO_STATE_KEY, GIT_STATUS_STATE_KEY, IMAGE_VIEW_STATE_KEY, REGIONS_STATE_KEY,
    REGISTERS_STATE_KEY, SCRATCH_STATE_KEY, TERMINAL_STATE_KEY, UNDO_FILE_VIEW_STATE_KEY,
    UNDO_TREE_STATE_KEY,
};
#[cfg(any(feature = "lsp", feature = "plugins"))]
use crate::document::runtime::{LocationListState, LOCATION_LIST_STATE_KEY};
use crate::history::{EditTransaction, UndoTree};
use crate::syntax::Syntax;
use crate::term::terminal::Terminal;
use definitions::DocumentOptions;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DocumentId(u64);

impl DocumentId {
    #[must_use]
    pub(crate) const fn new(id: u64) -> Self {
        Self(id)
    }

    #[must_use]
    pub(crate) const fn get(self) -> u64 {
        self.0
    }

    pub(crate) const fn next(self) -> Self {
        Self(self.0 + 1)
    }
}

impl std::fmt::Display for DocumentId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

enum AnnotationUndo {
    Insertion {
        start: usize,
        new_end: usize,
        line_inserts: Vec<usize>,
    },
    Snapshot(Vec<crate::annotations::Annotation>),
    Joined(Vec<Self>),
}

enum AnnotationUndoHint {
    Insertion {
        start: usize,
        new_end: usize,
        line_inserts: Vec<usize>,
    },
    Snapshot,
}

#[derive(Debug, Clone)]
pub(crate) struct DirEntry {
    pub(crate) path: PathBuf,
    pub(crate) is_dir: bool,
    pub(crate) id: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TransferKind {
    Copy,
    Move,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DirectoryTransfer {
    pub(crate) source: PathBuf,
    pub(crate) name: String,
    pub(crate) is_dir: bool,
    pub(crate) kind: TransferKind,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct DirectoryDiff {
    pub(crate) renames: Vec<(PathBuf, String)>,
    pub(crate) transfers: Vec<DirectoryTransfer>,
    pub(crate) deletes: Vec<PathBuf>,
    pub(crate) creates: Vec<String>,
}

impl DirectoryDiff {
    pub(crate) fn is_empty(&self) -> bool {
        self.renames.is_empty()
            && self.transfers.is_empty()
            && self.deletes.is_empty()
            && self.creates.is_empty()
    }

    fn without(mut self, applied: &Self) -> Self {
        if applied.is_empty() {
            return self;
        }
        self.renames
            .retain(|(old, _)| !applied.renames.iter().any(|(done, _)| done == old));
        self.transfers
            .retain(|entry| !applied.transfers.contains(entry));
        self.deletes.retain(|path| !applied.deletes.contains(path));
        self.creates.retain(|name| !applied.creates.contains(name));
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GitStatusAction {
    Stage(PathBuf),
    Unstage {
        path: PathBuf,
        orig_path: Option<PathBuf>,
    },
    Discard {
        path: PathBuf,
        orig_path: Option<PathBuf>,
        was_untracked: bool,
    },
    StageHunk {
        path: PathBuf,
        hunk: crate::git::diff::Hunk,
        is_new_file: bool,
    },
    UnstageHunk {
        path: PathBuf,
        hunk: crate::git::diff::Hunk,
    },
    DiscardHunk {
        path: PathBuf,
        hunk: crate::git::diff::Hunk,
        staged_side: bool,
    },
}

#[cfg(any(feature = "lsp", feature = "plugins"))]
#[derive(Debug, Clone, Hash)]
pub(crate) struct LocationEntry {
    pub(crate) uri: String,
    pub(crate) line: u32,
    pub(crate) col: u32,
    pub(crate) display: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GitCommitTarget {
    New,
    Amend,
    #[cfg(test)]
    RebaseReword {
        rebase_doc_id: DocumentId,
    },
    RebasePlanReword {
        rebase_doc_id: DocumentId,
        sha: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineEnding {
    LF,
    Crlf,
}

impl LineEnding {
    #[must_use]
    pub(crate) const fn as_bytes(self) -> &'static [u8] {
        match self {
            Self::LF => b"\n",
            Self::Crlf => b"\r\n",
        }
    }

    #[must_use]
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::LF => "lf",
            Self::Crlf => "crlf",
        }
    }
}

pub(crate) struct Document {
    pub(crate) id: DocumentId,
    buffer: TextBuffer,
    options: crate::tracked::Tracked<DocumentOptions>,
    file_path: Option<PathBuf>,
    readonly_override: bool,
    pub(crate) syntax: Option<Syntax>,
    pub(crate) history: UndoTree,
    current_transaction: Option<EditTransaction>,
    transaction_depth: usize,
    handle: DocumentHandle,
    view_state: crate::viewport::ScrollPosition,
    pub(crate) kind: BufferKind,
    pub(crate) state: StateSlot,
    vars: crate::tracked::Tracked<
        std::collections::HashMap<String, crate::annotations::value::Value>,
    >,
    pub(crate) annotations: AnnotationStore,
    pub(crate) marks: Vec<(char, crate::annotations::marker::Marker)>,
    selection_set: crate::selection::SelectionSet,
    visual_anchor: Option<usize>,
    #[cfg(any(feature = "plugins", feature = "lsp"))]
    journal: ops::ChangeJournal,
    pending_annotation_snapshot: Option<Vec<crate::annotations::Annotation>>,
    annotation_undo_stack: Vec<AnnotationUndo>,
    annotation_redo_stack: Vec<AnnotationUndo>,
    content_version: u64,
    buffer_replaced: bool,
    undo_tree_preview: Option<DocumentId>,
    #[cfg(feature = "lsp")]
    pending_lsp_edits: Vec<crate::history::EditOperation>,
    #[cfg(feature = "lsp")]
    lsp_synced_revision: u64,
    #[cfg(feature = "lsp")]
    lsp_full_sync_needed: bool,
    ghost_preview: Option<GhostPreview>,
    syntax_settle: syntax_sync::SyntaxSettle,
}

macro_rules! state_get {
    ($vis:vis fn $name:ident(&self) -> $ret:ty = $key:expr, |$s:ident| $body:expr) => {
        $vis fn $name(&self) -> Option<$ret> {
            self.state.try_get($key).map(|$s| $body)
        }
    };
}

macro_rules! state_get_opt {
    ($vis:vis fn $name:ident(&self) -> $ret:ty = $key:expr, |$s:ident| $body:expr) => {
        $vis fn $name(&self) -> Option<$ret> {
            self.state.try_get($key).and_then(|$s| $body)
        }
    };
}

macro_rules! state_set {
    ($vis:vis fn $name:ident(&mut self, $arg:ident: $arg_ty:ty) = $key:expr, |$s:ident| $body:expr) => {
        $vis fn $name(&mut self, $arg: $arg_ty) {
            if let Some($s) = self.state.try_get_mut($key) {
                $body
            }
        }
    };
}

impl Document {
    pub(crate) const fn buffer(&self) -> &TextBuffer {
        &self.buffer
    }

    pub(crate) fn with_syntax<R>(
        &mut self,
        f: impl FnOnce(&mut Syntax, &TextBuffer) -> R,
    ) -> Option<R> {
        let syntax = self.syntax.as_mut()?;
        Some(f(syntax, &self.buffer))
    }

    pub(crate) const fn version(&self) -> u64 {
        self.content_version
    }

    #[cfg(feature = "treesitter")]
    pub(crate) fn set_syntax(&mut self, syntax: Syntax) {
        self.syntax = Some(syntax);
        self.reparse_syntax();
    }

    #[cfg(any(debug_assertions, test))]
    pub(crate) fn check_invariants(
        &self,
        registry: &crate::document::runtime::BufferKindRegistry,
        tier: crate::invariants::InvariantTier,
    ) -> Vec<String> {
        use crate::invariants::InvariantTier;

        let mut out = Vec::new();
        let id = self.id;

        if self.kind.descriptor().state_key() != self.state.key_id() {
            out.push(format!(
                "doc {id}: kind descriptor state_key {:?} != state.key_id() {:?}",
                self.kind.descriptor().state_key(),
                self.state.key_id()
            ));
        }

        if (self.transaction_depth == 0) != self.current_transaction.is_none() {
            out.push(format!(
                "doc {id}: transaction_depth={} but current_transaction.is_some()={}",
                self.transaction_depth,
                self.current_transaction.is_some()
            ));
        }

        for detail in self.history.check_invariants(tier) {
            out.push(format!("doc {id}: {detail}"));
        }
        if self.history.current == self.history.root_seq && !self.annotation_undo_stack.is_empty() {
            out.push(format!(
                "doc {id}: history.current == root_seq but annotation_undo_stack has {} entries",
                self.annotation_undo_stack.len()
            ));
        }

        out.extend(self.buffer.check_invariants(tier));
        out.extend(self.selection_set.check_invariants(&self.buffer, tier));

        if tier >= InvariantTier::Standard && !self.kind.id.is_builtin() {
            if let Some(current) = registry.get_by_id(self.kind.id) {
                if !std::sync::Arc::ptr_eq(&current, &self.kind.descriptor) {
                    out.push(format!(
                        "doc {id}: kind descriptor is stale (registry has since replaced the descriptor for id {:?})",
                        self.kind.id
                    ));
                }
            }
        }

        out
    }

    #[cfg(feature = "lsp")]
    pub(crate) fn lsp_char_offset_in_line(
        &self,
        line: usize,
        character: u32,
        encoding: crate::lsp::protocol::PositionEncoding,
    ) -> usize {
        let chars = self
            .line_chars(line)
            .map(super::character::Character::to_char_lossy);
        encoding.char_offset_in_line(chars, character)
    }

    #[cfg(feature = "lsp")]
    pub(crate) fn lsp_position_units_in_line(
        &self,
        line: usize,
        char_offset: usize,
        encoding: crate::lsp::protocol::PositionEncoding,
    ) -> u32 {
        let chars = self
            .line_chars(line)
            .map(super::character::Character::to_char_lossy);
        encoding.units_for_char_offset(chars, char_offset)
    }

    #[cfg(feature = "lsp")]
    pub(crate) fn take_incremental_lsp_changes(
        &mut self,
        encoding: crate::lsp::protocol::PositionEncoding,
    ) -> Option<(crate::lsp::protocol::LspRange, String)> {
        use crate::character::Character;
        use crate::history::EditOperation;
        use crate::lsp::protocol::{LspPosition, LspRange};

        let complete = self.pending_lsp_edits_are_complete();
        let mut ops = std::mem::take(&mut self.pending_lsp_edits);
        self.lsp_synced_revision = self.buffer.revision;
        self.lsp_full_sync_needed = false;
        if !complete {
            return None;
        }
        if ops.len() > 1 {
            let (position, text) = combine_insert_run(&ops)?;
            let units = self.lsp_position_units_in_line(
                position.line as usize,
                position.col as usize,
                encoding,
            );
            let pos = LspPosition {
                line: position.line,
                character: units,
            };
            let text: String = text.iter().copied().map(Character::to_char_lossy).collect();
            return Some((
                LspRange {
                    start: pos.clone(),
                    end: pos,
                },
                text,
            ));
        }
        let op = ops.pop()?;

        let single_line = |c: &Character| !matches!(c, Character::Newline);
        match op {
            EditOperation::Insert { position, text, .. } => {
                let units = self.lsp_position_units_in_line(
                    position.line as usize,
                    position.col as usize,
                    encoding,
                );
                let pos = LspPosition {
                    line: position.line,
                    character: units,
                };
                let text: String = text.iter().copied().map(Character::to_char_lossy).collect();
                Some((
                    LspRange {
                        start: pos.clone(),
                        end: pos,
                    },
                    text,
                ))
            }
            EditOperation::Delete {
                range,
                deleted_text,
            } => {
                if range.start.line != range.end.line || !deleted_text.iter().all(single_line) {
                    return None;
                }
                let (start, end) = self.lsp_range_across_removed(
                    range,
                    deleted_text.len(),
                    &deleted_text,
                    encoding,
                );
                Some((LspRange { start, end }, String::new()))
            }
            EditOperation::Replace {
                range,
                old_text,
                new_text,
            } => {
                if range.start.line != range.end.line || !old_text.iter().all(single_line) {
                    return None;
                }
                let (start, end) =
                    self.lsp_range_across_removed(range, old_text.len(), &old_text, encoding);
                let text: String = new_text
                    .iter()
                    .copied()
                    .map(Character::to_char_lossy)
                    .collect();
                Some((LspRange { start, end }, text))
            }
            EditOperation::BlockChange { .. } => None,
        }
    }

    #[cfg(feature = "lsp")]
    fn lsp_range_across_removed(
        &self,
        range: crate::history::Range,
        removed_len: usize,
        removed_text: &[crate::character::Character],
        encoding: crate::lsp::protocol::PositionEncoding,
    ) -> (
        crate::lsp::protocol::LspPosition,
        crate::lsp::protocol::LspPosition,
    ) {
        use crate::lsp::protocol::LspPosition;

        let start_units = self.lsp_position_units_in_line(
            range.start.line as usize,
            range.start.col as usize,
            encoding,
        );
        let prefix = self
            .line_chars(range.start.line as usize)
            .map(super::character::Character::to_char_lossy)
            .take(range.start.col as usize);
        let removed = removed_text
            .iter()
            .copied()
            .map(super::character::Character::to_char_lossy);
        let end_char_offset = range.start.col as usize + removed_len;
        let end_units = encoding.units_for_char_offset(prefix.chain(removed), end_char_offset);

        (
            LspPosition {
                line: range.start.line,
                character: start_units,
            },
            LspPosition {
                line: range.end.line,
                character: end_units,
            },
        )
    }

    #[cfg(feature = "lsp")]
    pub(crate) fn discard_pending_lsp_changes(&mut self) {
        self.pending_lsp_edits.clear();
        self.lsp_synced_revision = self.buffer.revision;
        self.lsp_full_sync_needed = false;
    }

    #[cfg(feature = "lsp")]
    pub(crate) const fn mark_lsp_full_sync(&mut self) {
        self.lsp_full_sync_needed = true;
    }

    #[cfg(feature = "lsp")]
    pub(crate) const fn has_pending_lsp_edits(&self) -> bool {
        self.lsp_full_sync_needed
            || !self.pending_lsp_edits.is_empty()
            || self.buffer.revision != self.lsp_synced_revision
    }

    #[cfg(feature = "lsp")]
    const fn pending_lsp_edits_are_complete(&self) -> bool {
        let recorded = self.pending_lsp_edits.len() as u64;
        !self.lsp_full_sync_needed
            && self.buffer.revision.wrapping_sub(self.lsp_synced_revision) == recorded
    }

    #[cfg(feature = "lsp")]
    fn line_chars(&self, line: usize) -> impl Iterator<Item = crate::character::Character> + '_ {
        let start = self.buffer.line_start(line);
        let end = if line + 1 < self.buffer.line_count() {
            self.buffer.line_start(line + 1)
        } else {
            self.buffer.len()
        };
        self.buffer.chars(start..end)
    }

    pub(crate) const fn handle(&self) -> DocumentHandle {
        self.handle
    }

    pub(crate) const fn set_handle(&mut self, handle: DocumentHandle) {
        self.handle = handle;
    }

    pub(crate) fn descriptor(&self) -> &KindDescriptor {
        self.kind.descriptor()
    }

    pub(crate) const fn buffer_kind_id(&self) -> BufferKindId {
        self.kind.id()
    }

    pub(crate) fn policies(&self) -> &BufferPolicies {
        self.kind.policies()
    }

    pub(crate) fn key_fallback(&self) -> KeyFallback {
        self.policies().key_fallback
    }

    pub(crate) fn projection(&self) -> TextProjection {
        self.policies().projection
    }

    pub(crate) fn matches_kind(&self, id: BufferKindId) -> bool {
        self.buffer_kind_id() == id
    }

    pub(crate) fn help_lines(&self) -> Option<&[String]> {
        self.descriptor().help_lines()
    }

    pub(crate) fn terminal(&self) -> Option<&Terminal> {
        self.state
            .try_get(TERMINAL_STATE_KEY)
            .and_then(|s| s.terminal.as_ref())
    }

    #[cfg(all(feature = "terminal_emulation", feature = "plugins"))]
    pub(crate) fn terminal_live(&self) -> Option<crate::term::terminal::TerminalLive> {
        self.terminal().map(Terminal::live)
    }

    pub(crate) fn terminal_mut(&mut self) -> Option<&mut Terminal> {
        self.state
            .try_get_mut(TERMINAL_STATE_KEY)
            .and_then(|s| s.terminal.as_mut())
    }

    pub(crate) fn terminal_cursor(&self) -> Option<(usize, usize)> {
        self.state
            .try_get(TERMINAL_STATE_KEY)
            .and_then(|s| s.terminal_cursor)
    }

    pub(crate) fn terminal_cell_colors(&self) -> Option<&[crate::color::CellColorSpan]> {
        self.state
            .try_get(TERMINAL_STATE_KEY)
            .map(|state| state.terminal_cell_colors.as_slice())
    }

    /// Content displacement since the last rendered terminal snapshot; positive
    /// values mean content moved up. Unknown scrolls fall back to screen diffing.
    pub(crate) fn terminal_scroll(&self) -> isize {
        self.state
            .try_get(TERMINAL_STATE_KEY)
            .and_then(|state| state.terminal_scroll)
            .unwrap_or(0)
    }

    pub(crate) fn clear_terminal_scroll(&mut self) {
        if let Some(state) = self.state.try_get_mut(TERMINAL_STATE_KEY) {
            state.terminal_scroll = Some(0);
        }
    }

    #[cfg(test)]
    fn is_file(&self) -> bool {
        self.buffer_kind_id() == BufferKindId::FILE
    }

    pub(crate) fn is_terminal(&self) -> bool {
        self.buffer_kind_id() == BufferKindId::TERMINAL
    }

    pub(crate) fn is_directory(&self) -> bool {
        self.buffer_kind_id() == BufferKindId::DIRECTORY
    }

    #[cfg(test)]
    fn is_undotree(&self) -> bool {
        self.buffer_kind_id() == BufferKindId::UNDO_TREE
    }

    pub(crate) fn is_messages(&self) -> bool {
        self.buffer_kind_id() == BufferKindId::MESSAGES
    }

    pub(crate) fn is_registers(&self) -> bool {
        self.buffer_kind_id() == BufferKindId::REGISTERS
    }

    pub(crate) fn registers_filter(&self) -> Option<String> {
        self.state
            .try_get(REGISTERS_STATE_KEY)
            .and_then(|state| state.filter.clone())
    }

    pub(crate) fn set_registers_filter(&mut self, filter: Option<String>) {
        if let Some(state) = self.state.try_get_mut(REGISTERS_STATE_KEY) {
            state.filter = filter;
        }
    }

    pub(crate) fn is_clipboard_entry(&self) -> bool {
        self.buffer_kind_id() == BufferKindId::CLIPBOARD_ENTRY
    }

    pub(crate) fn is_clipboard_index(&self) -> bool {
        self.buffer_kind_id() == BufferKindId::CLIPBOARD
    }
    pub(crate) fn is_any_clipboard(&self) -> bool {
        self.buffer_kind_id() == BufferKindId::CLIPBOARD
            || self.buffer_kind_id() == BufferKindId::CLIPBOARD_ENTRY
    }

    pub(crate) fn is_git_status(&self) -> bool {
        self.buffer_kind_id() == BufferKindId::GIT_STATUS
    }

    pub(crate) fn is_git_commit_message(&self) -> bool {
        self.buffer_kind_id() == BufferKindId::GIT_COMMIT_MESSAGE
    }

    pub(crate) fn is_git_blame(&self) -> bool {
        self.buffer_kind_id() == BufferKindId::GIT_BLAME
    }

    pub(crate) fn is_git_log(&self) -> bool {
        self.buffer_kind_id() == BufferKindId::GIT_LOG
    }

    pub(crate) fn is_git_rebase_todo(&self) -> bool {
        self.buffer_kind_id() == BufferKindId::GIT_REBASE_TODO
    }

    pub(crate) fn is_special(&self) -> bool {
        self.buffer_kind_id() != BufferKindId::FILE
    }

    pub(crate) fn ghost_cut_allowed(&self) -> bool {
        self.policies().ghost_cut == GhostCutPolicy::Allow
    }

    #[cfg(test)]
    pub(crate) fn is_interface_mode(&self) -> bool {
        self.policies().navigation == runtime::NavigationPolicy::ActionRows
    }

    pub(crate) fn is_read_only(&self) -> bool {
        match self.policies().read_only {
            ReadOnlyPolicy::FixedReadOnly => true,
            ReadOnlyPolicy::FixedWritable => false,
            ReadOnlyPolicy::DocumentOverride => self.readonly_override,
        }
    }

    pub(crate) fn set_read_only(&mut self, on: bool) {
        if on {
            self.commit_pending_ghost();
        }
        self.readonly_override = on;
    }

    state_get!(pub(crate) fn directory_path(&self) -> &PathBuf = DIRECTORY_STATE_KEY, |s| &s.path);
    state_get!(pub(crate) fn directory_entries(&self) -> &[DirEntry] = DIRECTORY_STATE_KEY, |s| s.entries.as_slice());
    state_get!(pub(crate) fn directory_show_hidden(&self) -> bool = DIRECTORY_STATE_KEY, |s| s.show_hidden);
    state_set!(pub(crate) fn set_directory_show_hidden(&mut self, show_hidden: bool) = DIRECTORY_STATE_KEY, |s| s.show_hidden = show_hidden);
    pub(crate) fn record_directory_applied(&mut self, mut applied: DirectoryDiff) {
        if let Some(state) = self.state.try_get_mut(DIRECTORY_STATE_KEY) {
            state.applied.renames.append(&mut applied.renames);
            state.applied.transfers.append(&mut applied.transfers);
            state.applied.deletes.append(&mut applied.deletes);
            state.applied.creates.append(&mut applied.creates);
        }
    }
    pub(crate) fn convert_to_file(&mut self) {
        self.kind = BufferKind::for_builtin(BufferKindId::FILE);
        self.state = StateSlot::new(FILE_STATE_KEY, FileState);
    }

    pub(crate) fn convert_to_file_preview(&mut self) {
        self.kind = BufferKind::for_builtin(BufferKindId::FILE_PREVIEW);
        self.state = StateSlot::new(FILE_STATE_KEY, FileState);
    }

    pub(crate) fn convert_to_directory(&mut self, path: PathBuf) {
        self.kind = BufferKind::for_builtin(BufferKindId::DIRECTORY);
        self.state = StateSlot::new(
            DIRECTORY_STATE_KEY,
            DirectoryState {
                path,
                entries: vec![],
                incoming: Vec::new(),
                show_hidden: false,
                applied: DirectoryDiff::default(),
            },
        );
    }

    pub(crate) fn convert_to_undo_file_view(&mut self) {
        self.kind = BufferKind::for_builtin(BufferKindId::UNDO_FILE_VIEW);
        self.state = StateSlot::new(UNDO_FILE_VIEW_STATE_KEY, UndoFileViewState::default());
    }

    /// Show `image` read-only, with a one-line summary above it.
    pub(crate) fn convert_to_image_view(
        &mut self,
        image: std::sync::Arc<crate::image_view::DecodedImage>,
    ) {
        self.kind = BufferKind::for_builtin(BufferKindId::IMAGE_VIEW);
        self.replace_content(image.summary(), crate::document::ops::ContentKind::Load);
        self.state = StateSlot::new(IMAGE_VIEW_STATE_KEY, ImageViewState { image });
    }

    state_get!(pub(crate) fn image(&self) -> &std::sync::Arc<crate::image_view::DecodedImage> = IMAGE_VIEW_STATE_KEY, |s| &s.image);

    state_get!(pub(crate) fn undotree_linked_doc_id(&self) -> DocumentId = UNDO_TREE_STATE_KEY, |s| s.linked_doc_id);
    state_get!(pub(crate) fn undotree_sequences(&self) -> &[crate::history::EditSeq] = UNDO_TREE_STATE_KEY, |s| s.sequences.as_slice());
    state_get!(pub(crate) fn clipboard_entries(&self) -> &[crate::clipboard::Clip] = CLIPBOARD_STATE_KEY, |s| s.entries.as_slice());

    pub(crate) fn clipboard_entry(&self, idx: usize) -> Option<&[crate::character::Character]> {
        self.clipboard_clip(idx).map(crate::clipboard::Clip::text)
    }

    state_get!(pub(crate) fn clipboard_entry_index(&self) -> Option<usize> = CLIPBOARD_ENTRY_STATE_KEY, |s| s.entry_index);

    pub(crate) fn convert_to_clipboard_entry(&mut self, entry_index: Option<usize>) {
        self.kind = BufferKind::for_builtin(BufferKindId::CLIPBOARD_ENTRY);
        self.state = StateSlot::new(
            CLIPBOARD_ENTRY_STATE_KEY,
            ClipboardEntryState { entry_index },
        );
    }

    #[cfg(feature = "lsp")]
    pub(crate) fn location_list_entry_at(&self, line: usize) -> Option<LocationEntry> {
        self.state
            .try_get(LOCATION_LIST_STATE_KEY)
            .and_then(|s| s.entries.get(line).cloned())
    }

    #[cfg(feature = "lsp")]
    pub(crate) fn set_location_list(&mut self, entries: Vec<LocationEntry>) {
        self.kind = BufferKind::for_builtin(BufferKindId::LOCATION_LIST);
        self.state = StateSlot::new(LOCATION_LIST_STATE_KEY, LocationListState { entries });
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn location_list_entries(&self) -> Result<&[LocationEntry], String> {
        if self.kind != BufferKindId::LOCATION_LIST {
            return Err(format!(
                "buffer is not a location list (kind: {})",
                self.kind
            ));
        }
        self.state
            .try_get(LOCATION_LIST_STATE_KEY)
            .map(|state| state.entries.as_slice())
            .ok_or_else(|| "location list buffer has invalid state".to_string())
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn replace_location_list_entries(
        &mut self,
        entries: Vec<LocationEntry>,
    ) -> Result<(), String> {
        self.location_list_entries()?;
        if entries
            .iter()
            .any(|entry| entry.display.contains(['\n', '\r']))
        {
            return Err("location list entry display must be a single line".to_string());
        }
        let mut content = String::new();
        for (index, entry) in entries.iter().enumerate() {
            if index != 0 {
                content.push('\n');
            }
            content.push_str(&entry.display);
        }
        self.replace_content(&content, crate::document::ops::ContentKind::Load);
        self.state = StateSlot::new(LOCATION_LIST_STATE_KEY, LocationListState { entries });
        Ok(())
    }

    state_get!(pub(crate) fn regions_source_doc_id(&self) -> DocumentId = REGIONS_STATE_KEY, |s| s.source_doc_id);

    pub(crate) fn set_regions(&mut self, source_doc_id: DocumentId) {
        self.kind = BufferKind::for_builtin(BufferKindId::REGIONS);
        self.state = StateSlot::new(REGIONS_STATE_KEY, RegionsState { source_doc_id });
    }

    state_get!(fn scratch_title(&self) -> &str = SCRATCH_STATE_KEY, |s| s.title.as_str());

    pub(crate) fn convert_to_scratch(&mut self, title: String) {
        self.kind = BufferKind::for_builtin(BufferKindId::SCRATCH);
        self.state = StateSlot::new(SCRATCH_STATE_KEY, ScratchState { title });
    }

    state_get!(pub(crate) fn buffer_list_entries(&self) -> &[DocumentId] = BUFFER_LIST_STATE_KEY, |s| s.entries.as_slice());

    pub(crate) fn git_status_hunk(
        &self,
        path: &Path,
        staged_side: bool,
        hunk_index: usize,
    ) -> Option<crate::git::diff::Hunk> {
        self.state.try_get(GIT_STATUS_STATE_KEY).and_then(|s| {
            s.expanded_diffs
                .get(&(path.to_path_buf(), staged_side))
                .and_then(|h| h.get(hunk_index).cloned())
        })
    }

    state_get!(pub(crate) fn git_commit_target(&self) -> &GitCommitTarget = GIT_COMMIT_MESSAGE_STATE_KEY, |s| &s.target);
    state_get!(pub(crate) fn git_blame_path(&self) -> &Path = GIT_BLAME_STATE_KEY, |s| s.path.as_path());
    state_get!(pub(crate) fn git_blame_linked_doc_id(&self) -> DocumentId = GIT_BLAME_STATE_KEY, |s| s.linked_doc_id);
    state_get!(pub(crate) fn git_blame_linked_window_id(&self) -> crate::split::window::WindowId = GIT_BLAME_STATE_KEY, |s| s.linked_window_id);
    state_set!(pub(crate) fn set_git_blame_linked_window_id(&mut self, window_id: crate::split::window::WindowId) = GIT_BLAME_STATE_KEY, |s| s.linked_window_id = window_id);
    state_get_opt!(pub(crate) fn git_blame_at_commit(&self) -> &str = GIT_BLAME_STATE_KEY, |s| s.at_commit.as_deref());
    state_set!(pub(crate) fn set_git_blame_at_commit(&mut self, at_commit: Option<String>) = GIT_BLAME_STATE_KEY, |s| s.at_commit = at_commit);
    state_get!(pub(crate) fn git_blame_history(&self) -> &[Option<String>] = GIT_BLAME_STATE_KEY, |s| s.history.as_slice());

    pub(crate) fn push_git_blame_history(&mut self, commit: Option<String>) {
        if let Some(s) = self.state.try_get_mut(GIT_BLAME_STATE_KEY) {
            s.history.push(commit);
        }
    }

    /// Step the blame view back to the commit it showed before the last push.
    pub(crate) fn rewind_git_blame_history(&mut self) {
        let Some(previous) = self
            .state
            .try_get_mut(GIT_BLAME_STATE_KEY)
            .and_then(|s| s.history.pop())
        else {
            return;
        };
        self.set_git_blame_at_commit(previous);
    }

    pub(crate) fn git_blame_lines_len(&self) -> usize {
        self.state
            .try_get(GIT_BLAME_STATE_KEY)
            .map_or(0, |s| s.lines.len())
    }

    state_get_opt!(pub(crate) fn git_blame_wrap_key(&self) -> (DocumentId, usize, usize, u64) = GIT_BLAME_STATE_KEY, |s| s.wrap_key);
    state_get!(pub(crate) fn git_log_commits(&self) -> &[crate::git::log::CommitSummary] = GIT_LOG_STATE_KEY, |s| s.commits.as_slice());
    state_get_opt!(pub(crate) fn git_log_expanded(&self) -> &str = GIT_LOG_STATE_KEY, |s| s.expanded.as_deref());
    #[cfg(test)]
    state_get_opt!(pub(crate) fn git_log_expanded_body(&self) -> &str = GIT_LOG_STATE_KEY, |s| s.expanded_body.as_deref());
    state_get!(pub(crate) fn git_rebase_base(&self) -> &str = GIT_REBASE_TODO_STATE_KEY, |s| s.base.as_str());
    state_get!(pub(crate) fn git_rebase_branch(&self) -> &str = GIT_REBASE_TODO_STATE_KEY, |s| s.branch.as_str());
    state_get_opt!(pub(crate) fn git_rebase_pause(&self) -> &crate::git::rebase::RebasePause = GIT_REBASE_TODO_STATE_KEY, |s| s.pause.as_ref());
    state_set!(pub(crate) fn set_git_rebase_pause(&mut self, pause: Option<crate::git::rebase::RebasePause>) = GIT_REBASE_TODO_STATE_KEY, |s| s.pause = pause);
    state_get!(pub(crate) fn git_rebase_steps(&self) -> &[crate::git::rebase::RebaseStep] = GIT_REBASE_TODO_STATE_KEY, |s| s.steps.as_slice());
    state_get!(pub(crate) fn git_rebase_message_overrides(&self) -> &std::collections::HashMap<String, String> = GIT_REBASE_TODO_STATE_KEY, |s| &s.message_overrides);

    pub(crate) fn git_view_query(
        &self,
    ) -> Option<(crate::git::query::GitQuery, crate::git::query::GitView)> {
        use crate::git::query::{GitQuery, GitView};
        if let Some(s) = self.state.try_get(GIT_STATUS_STATE_KEY) {
            return Some((s.query.clone(), GitView::Status));
        }
        if let Some(s) = self.state.try_get(GIT_LOG_STATE_KEY) {
            return Some((s.query.clone(), s.query.view()));
        }
        if let Some(s) = self.state.try_get(GIT_OUTPUT_STATE_KEY) {
            return Some((s.query.clone(), GitView::Text));
        }
        let s = self.state.try_get(GIT_BLAME_STATE_KEY)?;
        let mut args = vec!["blame".to_string()];
        args.extend(s.flags.iter().cloned());
        args.extend(s.at_commit.iter().cloned());
        args.push("--".to_string());
        args.push(s.path.to_string_lossy().into_owned());
        Some((GitQuery::new(args), GitView::Blame))
    }

    pub(crate) fn git_repo_root(&self) -> Option<&Path> {
        if let Some(s) = self.state.try_get(GIT_STATUS_STATE_KEY) {
            return Some(&s.repo_root);
        }
        if let Some(s) = self.state.try_get(GIT_COMMIT_MESSAGE_STATE_KEY) {
            return Some(&s.repo_root);
        }
        if let Some(s) = self.state.try_get(GIT_BLAME_STATE_KEY) {
            return Some(&s.repo_root);
        }
        if let Some(s) = self.state.try_get(GIT_LOG_STATE_KEY) {
            return Some(&s.repo_root);
        }
        if let Some(s) = self.state.try_get(GIT_REBASE_TODO_STATE_KEY) {
            return Some(&s.repo_root);
        }
        if let Some(s) = self.state.try_get(GIT_OUTPUT_STATE_KEY) {
            return Some(&s.repo_root);
        }
        None
    }

    pub(crate) fn git_output_label(&self) -> Option<String> {
        self.state
            .try_get(GIT_OUTPUT_STATE_KEY)
            .map(|s| format!("[Git: {}]", s.query.label()))
    }

    pub(crate) fn is_git_output(&self) -> bool {
        self.buffer_kind_id() == BufferKindId::GIT_OUTPUT
    }

    pub(crate) fn populate_git_output(&mut self, text: &str) {
        self.replace_content(
            text.trim_end_matches('\n'),
            crate::document::ops::ContentKind::Render,
        );
        self.history.mark_saved();
    }
}

#[cfg(feature = "lsp")]
fn advance_position(
    start: crate::history::Position,
    text: &[crate::character::Character],
) -> crate::history::Position {
    let mut line = start.line;
    let mut col = start.col;
    for ch in text {
        if matches!(ch, crate::character::Character::Newline) {
            line += 1;
            col = 0;
        } else {
            col += 1;
        }
    }
    crate::history::Position { line, col }
}

#[cfg(feature = "lsp")]
fn combine_insert_run(
    ops: &[crate::history::EditOperation],
) -> Option<(crate::history::Position, Vec<crate::character::Character>)> {
    use crate::history::EditOperation;

    let EditOperation::Insert {
        position: first_pos,
        text: first_text,
        ..
    } = ops.first()?
    else {
        return None;
    };

    let mut combined = first_text.clone();
    let mut expected_next = advance_position(*first_pos, first_text);
    for op in &ops[1..] {
        let EditOperation::Insert { position, text, .. } = op else {
            return None;
        };
        if *position != expected_next {
            return None;
        }
        combined.extend_from_slice(text);
        expected_next = advance_position(*position, text);
    }

    Some((*first_pos, combined))
}

#[cfg(test)]
mod tests;
