#[cfg(any(feature = "lsp", feature = "plugins"))]
use super::LocationEntry;
use super::{DirEntry, DocumentId, GitCommitTarget};
use crate::action::table::{self, KindActionSpec};
use std::borrow::Cow;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BufferKindId(pub NonZeroU32);

impl BufferKindId {
    pub(crate) const FILE: Self = Self(NonZeroU32::new(1).unwrap());
    pub(crate) const TERMINAL: Self = Self(NonZeroU32::new(2).unwrap());
    pub(crate) const DIRECTORY: Self = Self(NonZeroU32::new(3).unwrap());
    pub(crate) const UNDO_TREE: Self = Self(NonZeroU32::new(4).unwrap());
    pub(crate) const MESSAGES: Self = Self(NonZeroU32::new(5).unwrap());
    pub(crate) const CLIPBOARD: Self = Self(NonZeroU32::new(6).unwrap());
    pub(crate) const CLIPBOARD_ENTRY: Self = Self(NonZeroU32::new(7).unwrap());
    pub(crate) const LOCATION_LIST: Self = Self(NonZeroU32::new(8).unwrap());
    pub(crate) const REGIONS: Self = Self(NonZeroU32::new(9).unwrap());
    pub(crate) const SCRATCH: Self = Self(NonZeroU32::new(10).unwrap());
    pub(crate) const GIT_STATUS: Self = Self(NonZeroU32::new(11).unwrap());
    pub(crate) const GIT_COMMIT_MESSAGE: Self = Self(NonZeroU32::new(12).unwrap());
    pub(crate) const GIT_BLAME: Self = Self(NonZeroU32::new(13).unwrap());
    pub(crate) const GIT_LOG: Self = Self(NonZeroU32::new(14).unwrap());
    pub(crate) const GIT_REBASE_TODO: Self = Self(NonZeroU32::new(15).unwrap());
    pub(crate) const BUFFER_LIST: Self = Self(NonZeroU32::new(16).unwrap());
    pub(crate) const UNDO_FILE_VIEW: Self = Self(NonZeroU32::new(17).unwrap());
    pub(crate) const IMAGE_VIEW: Self = Self(NonZeroU32::new(18).unwrap());
    pub(crate) const GIT_OUTPUT: Self = Self(NonZeroU32::new(19).unwrap());
    pub(crate) const FILE_PREVIEW: Self = Self(NonZeroU32::new(20).unwrap());
    pub(crate) const REGISTERS: Self = Self(NonZeroU32::new(21).unwrap());

    const RESERVED_BUILTIN_END: u32 = 64;

    #[cfg(feature = "plugins")]
    const FIRST_RUNTIME_ID: u32 = 65;

    #[cfg(test)]
    #[must_use]
    pub(crate) const fn new(id: NonZeroU32) -> Self {
        Self(id)
    }

    #[must_use]
    const fn get(self) -> u32 {
        self.0.get()
    }

    #[must_use]
    pub(super) const fn is_builtin(self) -> bool {
        self.get() <= Self::RESERVED_BUILTIN_END
    }
}

impl std::fmt::Display for BufferKindId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0.get())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct DocumentHandle {
    pub(crate) doc_id: DocumentId,
    instance: u64,
}

impl DocumentHandle {
    #[must_use]
    pub(crate) const fn new(doc_id: DocumentId, instance: u64) -> Self {
        Self { doc_id, instance }
    }

    #[must_use]
    pub(crate) const fn doc_id(self) -> DocumentId {
        self.doc_id
    }
}

impl std::fmt::Display for DocumentHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}", self.doc_id, self.instance)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ReadOnlyPolicy {
    FixedReadOnly,
    FixedWritable,
    DocumentOverride,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ClosePolicy {
    ConfirmDirty,
    DiscardDirty,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum StructuralEditPolicy {
    FreeText,
    PreserveRows,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum GhostCutPolicy {
    Allow,
    Deny,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum InputPolicy {
    EditorText,
    TerminalRaw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum TextProjectionPolicy {
    PlainText,
    StructuredRows,
    ScreenGrid,
}

pub(super) type TextProjection = TextProjectionPolicy;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum NavigationPolicy {
    Text,
    ActionRows,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum LanguageServicesPolicy {
    FileBacked,
    Virtual,
    ProcessBacked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum KeyFallback {
    Normal,
    #[cfg(feature = "plugins")]
    Global,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct BufferPolicies {
    pub(crate) read_only: ReadOnlyPolicy,
    pub(crate) close: ClosePolicy,
    pub(super) structural_edit: StructuralEditPolicy,
    pub(super) ghost_cut: GhostCutPolicy,
    input: InputPolicy,
    pub(super) projection: TextProjectionPolicy,
    pub(crate) navigation: NavigationPolicy,
    pub(crate) language_services: LanguageServicesPolicy,
    pub(crate) key_fallback: KeyFallback,
}

impl BufferPolicies {
    #[must_use]
    pub(crate) const fn file_default() -> Self {
        Self {
            read_only: ReadOnlyPolicy::DocumentOverride,
            close: ClosePolicy::ConfirmDirty,
            structural_edit: StructuralEditPolicy::FreeText,
            ghost_cut: GhostCutPolicy::Allow,
            input: InputPolicy::EditorText,
            projection: TextProjectionPolicy::PlainText,
            navigation: NavigationPolicy::Text,
            language_services: LanguageServicesPolicy::FileBacked,
            key_fallback: KeyFallback::Normal,
        }
    }

    #[must_use]
    const fn read_only_panel() -> Self {
        Self {
            read_only: ReadOnlyPolicy::FixedReadOnly,
            close: ClosePolicy::DiscardDirty,
            structural_edit: StructuralEditPolicy::PreserveRows,
            ghost_cut: GhostCutPolicy::Deny,
            input: InputPolicy::EditorText,
            projection: TextProjectionPolicy::StructuredRows,
            navigation: NavigationPolicy::ActionRows,
            language_services: LanguageServicesPolicy::Virtual,
            key_fallback: KeyFallback::Normal,
        }
    }

    #[must_use]
    const fn read_only_list() -> Self {
        Self {
            navigation: NavigationPolicy::Text,
            ..Self::read_only_panel()
        }
    }

    #[must_use]
    const fn writable_scratch_text() -> Self {
        Self {
            read_only: ReadOnlyPolicy::FixedWritable,
            close: ClosePolicy::ConfirmDirty,
            structural_edit: StructuralEditPolicy::FreeText,
            ghost_cut: GhostCutPolicy::Allow,
            input: InputPolicy::EditorText,
            projection: TextProjectionPolicy::PlainText,
            navigation: NavigationPolicy::Text,
            language_services: LanguageServicesPolicy::Virtual,
            key_fallback: KeyFallback::Normal,
        }
    }
}

impl Default for BufferPolicies {
    fn default() -> Self {
        Self::file_default()
    }
}

#[cfg(feature = "plugins")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum DescriptorOwner {
    BuiltIn,
    Plugin {
        plugin_id: NonZeroU32,
        generation: NonZeroU32,
    },
}

#[cfg(feature = "plugins")]
impl DescriptorOwner {
    #[must_use]
    pub(crate) const fn plugin(plugin_id: NonZeroU32, generation: NonZeroU32) -> Self {
        Self::Plugin {
            plugin_id,
            generation,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TombstoneMetadata {
    reason: String,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum ActionDispatch {
    Native(&'static [KindActionSpec]),
    #[cfg(feature = "plugins")]
    Lua,
    Disabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SaveResult {
    Saved,
    Rejected,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SaveDispatch {
    File,
    Directory,
    Clipboard,
    ClipboardEntry,
    Registers,
    GitCommitMessage,
    GitRebaseTodo,
    #[cfg(feature = "plugins")]
    Lua,
    Disabled,
    Reject,
}

type NativeCloseHandler = fn(DocumentHandle);

#[derive(Debug, Clone, Copy)]
pub(crate) enum CloseHandler {
    Native(NativeCloseHandler),
    #[cfg(feature = "plugins")]
    Lua,
}

const fn noop_close(_handle: DocumentHandle) {}

#[derive(Debug, Clone, Copy)]
pub(crate) enum ReloadDispatch {
    File,
    Directory,
    UndoTree,
    Messages,
    Registers,
    Clipboard,
    Git,
    BufferList,
    UndoFileView,
    ImageAsText,
    Unsupported,
}

impl CloseHandler {
    const NOOP: Self = Self::Native(noop_close);
}

#[derive(Debug, Clone)]
pub(crate) enum DisplayNameStrategy {
    KindName,
    FileName,
    Terminal,
    Label(Box<str>),
}

impl DisplayNameStrategy {
    #[must_use]
    fn resolve<'a>(
        &'a self,
        kind_name: &'a str,
        file_path: Option<&'a Path>,
        terminal_name: Option<&'a str>,
    ) -> Cow<'a, str> {
        match self {
            Self::KindName => Cow::Borrowed(kind_name),
            Self::FileName => file_path
                .and_then(Path::file_name)
                .map_or(Cow::Borrowed("[No Name]"), |name| name.to_string_lossy()),
            Self::Terminal => terminal_name.map_or(Cow::Borrowed("terminal"), Cow::Borrowed),
            Self::Label(label) => Cow::Borrowed(label.as_ref()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct StateKeyId {
    type_id: std::any::TypeId,
    name: &'static str,
}

impl StateKeyId {
    #[must_use]
    const fn of<T: 'static>(name: &'static str) -> Self {
        Self {
            type_id: std::any::TypeId::of::<T>(),
            name,
        }
    }
}

impl std::fmt::Display for StateKeyId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.name)
    }
}

#[derive(Debug)]
pub(crate) struct StateKey<T: 'static> {
    id: StateKeyId,
    _marker: std::marker::PhantomData<fn() -> T>,
}

impl<T: 'static> Clone for StateKey<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: 'static> Copy for StateKey<T> {}

impl<T: 'static> PartialEq for StateKey<T> {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl<T: 'static> Eq for StateKey<T> {}

impl<T: 'static> std::hash::Hash for StateKey<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.id.hash(state);
    }
}

impl<T: 'static> StateKey<T> {
    #[must_use]
    const fn new(name: &'static str) -> Self {
        Self {
            id: StateKeyId::of::<T>(name),
            _marker: std::marker::PhantomData,
        }
    }

    #[must_use]
    pub(crate) const fn id(&self) -> StateKeyId {
        self.id
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct FileState;
pub(super) static FILE_STATE_KEY: StateKey<FileState> = StateKey::new("file");

#[derive(Debug, Default)]
pub(super) struct TerminalState {
    pub(super) terminal: Option<crate::term::terminal::Terminal>,
    pub(super) terminal_cursor: Option<(usize, usize)>,
    pub(super) terminal_cell_colors: crate::color::CellColorSpans,
    pub(super) terminal_dirty: bool,
    pub(super) terminal_scroll_position: Option<crate::term::terminal::ScrollPosition>,
    pub(super) terminal_scroll: Option<isize>,
}
pub(super) static TERMINAL_STATE_KEY: StateKey<TerminalState> = StateKey::new("terminal");

#[derive(Debug, Clone)]
pub(super) struct DirectoryState {
    pub(super) path: PathBuf,
    pub(super) entries: Vec<DirEntry>,
    pub(super) incoming: Vec<(DirEntry, super::TransferKind)>,
    pub(super) show_hidden: bool,
    pub(super) applied: super::DirectoryDiff,
}
pub(super) static DIRECTORY_STATE_KEY: StateKey<DirectoryState> = StateKey::new("directory");

#[derive(Debug, Clone)]
pub(super) struct UndoTreeState {
    pub(super) linked_doc_id: DocumentId,
    pub(super) sequences: Vec<crate::history::EditSeq>,
}
pub(super) static UNDO_TREE_STATE_KEY: StateKey<UndoTreeState> = StateKey::new("undotree");

#[derive(Debug, Clone, Default)]
pub(super) struct MessagesState {
    pub(super) show_all: bool,
}
pub(super) static MESSAGES_STATE_KEY: StateKey<MessagesState> = StateKey::new("messages");

#[derive(Debug, Clone, Default)]
pub(super) struct ClipboardState {
    pub(super) entries: Vec<crate::clipboard::Clip>,
    pub(super) inserted: Vec<crate::clipboard::Clip>,
    pub(super) edit: super::clipboard::ClipboardEdit,
}
pub(super) static CLIPBOARD_STATE_KEY: StateKey<ClipboardState> = StateKey::new("clipboard");

#[derive(Debug, Clone, Default)]
pub(super) struct ClipboardEntryState {
    pub(super) entry_index: Option<usize>,
}
pub(super) static CLIPBOARD_ENTRY_STATE_KEY: StateKey<ClipboardEntryState> =
    StateKey::new("clipboard_entry");

#[cfg(any(feature = "lsp", feature = "plugins", debug_assertions, test))]
#[derive(Debug, Clone)]
pub(super) struct LocationListState {
    #[cfg(any(feature = "lsp", feature = "plugins"))]
    pub(super) entries: Vec<LocationEntry>,
}
#[cfg(any(feature = "lsp", feature = "plugins", debug_assertions, test))]
pub(super) static LOCATION_LIST_STATE_KEY: StateKey<LocationListState> =
    StateKey::new("location_list");

#[derive(Debug, Clone)]
pub(super) struct RegionsState {
    pub(super) source_doc_id: DocumentId,
}
pub(super) static REGIONS_STATE_KEY: StateKey<RegionsState> = StateKey::new("regions");

#[derive(Debug, Clone)]
pub(super) struct ScratchState {
    pub(super) title: String,
}
pub(super) static SCRATCH_STATE_KEY: StateKey<ScratchState> = StateKey::new("scratch");

#[derive(Debug, Clone)]
pub(super) struct GitStatusState {
    pub(super) repo_root: PathBuf,
    pub(super) query: crate::git::query::GitQuery,
    pub(super) snapshot: crate::git::status::StatusSnapshot,
    pub(super) expanded_diffs: HashMap<(PathBuf, bool), Vec<crate::git::diff::Hunk>>,
    pub(super) head_subject: Option<String>,
}
pub(super) static GIT_STATUS_STATE_KEY: StateKey<GitStatusState> = StateKey::new("git_status");

#[derive(Debug, Clone)]
pub(super) struct GitCommitMessageState {
    pub(super) repo_root: PathBuf,
    pub(super) target: GitCommitTarget,
}
pub(super) static GIT_COMMIT_MESSAGE_STATE_KEY: StateKey<GitCommitMessageState> =
    StateKey::new("git_commit_message");

#[derive(Debug, Clone)]
pub(super) struct GitBlameState {
    pub(super) repo_root: PathBuf,
    pub(super) linked_doc_id: DocumentId,
    pub(super) linked_window_id: crate::split::window::WindowId,
    pub(super) path: PathBuf,
    pub(super) flags: Vec<String>,
    pub(super) at_commit: Option<String>,
    pub(super) history: Vec<Option<String>>,
    pub(super) lines: Vec<crate::git::blame::BlameLine>,
    pub(super) wrap_rows: Vec<usize>,
    pub(super) wrap_key: Option<(DocumentId, usize, usize, u64)>,
}
pub(super) static GIT_BLAME_STATE_KEY: StateKey<GitBlameState> = StateKey::new("git_blame");

#[derive(Debug, Clone)]
pub(super) struct GitLogState {
    pub(super) repo_root: PathBuf,
    pub(super) query: crate::git::query::GitQuery,
    pub(super) commits: Vec<crate::git::log::CommitSummary>,
    pub(super) expanded: Option<String>,
    pub(super) expanded_body: Option<String>,
}
pub(super) static GIT_LOG_STATE_KEY: StateKey<GitLogState> = StateKey::new("git_log");

#[derive(Debug, Clone)]
pub(super) struct GitOutputState {
    pub(super) repo_root: PathBuf,
    pub(super) query: crate::git::query::GitQuery,
}
pub(super) static GIT_OUTPUT_STATE_KEY: StateKey<GitOutputState> = StateKey::new("git_output");

#[derive(Debug, Clone)]
pub(super) struct GitRebaseTodoState {
    pub(super) repo_root: PathBuf,
    pub(super) base: String,
    pub(super) branch: String,
    pub(super) pause: Option<crate::git::rebase::RebasePause>,
    pub(super) steps: Vec<crate::git::rebase::RebaseStep>,
    pub(super) message_overrides: HashMap<String, String>,
    pub(super) expanded_bodies: HashSet<String>,
    pub(super) original_bodies: HashMap<String, String>,
}
pub(super) static GIT_REBASE_TODO_STATE_KEY: StateKey<GitRebaseTodoState> =
    StateKey::new("git_rebase_todo");

#[derive(Debug, Clone, Default)]
pub(super) struct BufferListState {
    pub(super) entries: Vec<DocumentId>,
}
pub(super) static BUFFER_LIST_STATE_KEY: StateKey<BufferListState> = StateKey::new("buffer_list");

#[derive(Debug, Clone, Default)]
pub(super) struct RegistersState {
    pub(super) filter: Option<String>,
    pub(super) entries: Vec<(
        crate::annotations::AnnotationId,
        crate::register::ListedRegister,
    )>,
    pub(super) local_clip: Option<crate::clipboard::Clip>,
}
pub(super) static REGISTERS_STATE_KEY: StateKey<RegistersState> = StateKey::new("registers");

#[derive(Debug, Clone, Default)]
pub(super) struct UndoFileViewState {
    pub(super) sequences: Vec<crate::history::EditSeq>,
}
pub(super) static UNDO_FILE_VIEW_STATE_KEY: StateKey<UndoFileViewState> =
    StateKey::new("undo_file_view");

#[derive(Debug, Clone)]
pub(super) struct ImageViewState {
    pub(super) image: Arc<crate::image_view::DecodedImage>,
}
pub(super) static IMAGE_VIEW_STATE_KEY: StateKey<ImageViewState> = StateKey::new("image_view");

#[derive(Debug, Clone, Default)]
#[cfg(feature = "plugins")]
pub(crate) struct PluginBufferState;
#[cfg(feature = "plugins")]
pub(crate) static PLUGIN_BUFFER_STATE_KEY: StateKey<PluginBufferState> =
    StateKey::new("plugin_buffer_state");

pub(crate) struct StateSlot {
    key_id: StateKeyId,
    state: Box<dyn std::any::Any>,
}

impl StateSlot {
    pub(crate) fn new<T: 'static>(key: StateKey<T>, state: T) -> Self {
        Self {
            key_id: key.id(),
            state: Box::new(state),
        }
    }

    #[must_use]
    #[cfg(any(debug_assertions, test, feature = "plugins"))]
    pub(crate) const fn key_id(&self) -> StateKeyId {
        self.key_id
    }

    /// Returns the stored state if `key` matches and the stored type is `T`.
    #[must_use]
    pub(super) fn try_get<T: 'static>(&self, key: StateKey<T>) -> Option<&T> {
        if self.key_id == key.id() {
            self.state.downcast_ref::<T>()
        } else {
            None
        }
    }

    /// Mutable counterpart of [`Self::try_get`].
    pub(super) fn try_get_mut<T: 'static>(&mut self, key: StateKey<T>) -> Option<&mut T> {
        if self.key_id == key.id() {
            self.state.downcast_mut::<T>()
        } else {
            None
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct KindDescriptor {
    pub(crate) id: BufferKindId,
    pub(crate) name: Box<str>,
    pub(crate) policies: BufferPolicies,
    pub(crate) action_dispatch: ActionDispatch,
    pub(crate) save_dispatch: SaveDispatch,
    pub(crate) display_name: DisplayNameStrategy,
    pub(crate) help_lines: Option<Arc<[String]>>,
    pub(crate) on_close: CloseHandler,
    pub(crate) reload_dispatch: ReloadDispatch,
    #[cfg(any(debug_assertions, test, feature = "plugins"))]
    pub(crate) state_key: StateKeyId,
    #[cfg(feature = "plugins")]
    pub(crate) owner: DescriptorOwner,
    pub(crate) tombstone: Option<TombstoneMetadata>,
}

impl KindDescriptor {
    #[must_use]
    #[cfg(any(feature = "plugins", test))]
    pub(crate) const fn id(&self) -> BufferKindId {
        self.id
    }

    #[must_use]
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub(super) const fn policies(&self) -> &BufferPolicies {
        &self.policies
    }

    #[must_use]
    #[cfg(any(debug_assertions, test, feature = "plugins"))]
    pub(crate) const fn state_key(&self) -> StateKeyId {
        self.state_key
    }

    #[must_use]
    pub(crate) const fn is_tombstone(&self) -> bool {
        self.tombstone.is_some()
    }

    #[must_use]
    pub(super) fn help_lines(&self) -> Option<&[String]> {
        self.help_lines.as_deref()
    }

    #[must_use]
    #[cfg(feature = "plugins")]
    fn to_tombstone(&self, reason: String) -> Self {
        let mut policies = self.policies;
        policies.read_only = ReadOnlyPolicy::FixedReadOnly;
        policies.close = ClosePolicy::ConfirmDirty;
        policies.structural_edit = StructuralEditPolicy::PreserveRows;
        policies.ghost_cut = GhostCutPolicy::Deny;
        policies.input = InputPolicy::EditorText;
        policies.language_services = LanguageServicesPolicy::Virtual;
        Self {
            id: self.id,
            name: self.name.clone(),
            policies,
            action_dispatch: ActionDispatch::Disabled,
            save_dispatch: SaveDispatch::Disabled,
            display_name: self.display_name.clone(),
            help_lines: None,
            on_close: CloseHandler::NOOP,
            reload_dispatch: ReloadDispatch::Unsupported,
            state_key: self.state_key,
            owner: self.owner,
            tombstone: Some(TombstoneMetadata { reason }),
        }
    }

    #[must_use]
    pub(super) fn resolve_display_name<'a>(
        &'a self,
        file_path: Option<&'a Path>,
        terminal_name: Option<&'a str>,
    ) -> Cow<'a, str> {
        self.display_name
            .resolve(&self.name, file_path, terminal_name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RegistryError {
    DuplicateName(String),
    #[cfg(feature = "plugins")]
    InvalidId(BufferKindId),
    #[cfg(feature = "plugins")]
    IdExhausted,
    #[cfg(feature = "plugins")]
    ZeroId,
    NotBuiltinId(BufferKindId),
    AlreadyRegistered(BufferKindId),
}

impl std::fmt::Display for RegistryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DuplicateName(name) => write!(f, "buffer kind name '{name}' already registered"),
            #[cfg(feature = "plugins")]
            Self::InvalidId(id) => write!(f, "invalid buffer kind ID {id}"),
            #[cfg(feature = "plugins")]
            Self::IdExhausted => write!(f, "runtime buffer kind ID space exhausted"),
            #[cfg(feature = "plugins")]
            Self::ZeroId => write!(f, "buffer kind ID cannot be zero"),
            Self::NotBuiltinId(id) => write!(f, "ID {id} is outside reserved built-in range"),
            Self::AlreadyRegistered(id) => write!(f, "buffer kind ID {id} already registered"),
        }
    }
}

impl std::error::Error for RegistryError {}

pub(crate) struct BufferKindRegistry {
    names: HashMap<Box<str>, BufferKindId>,
    descriptors: HashMap<BufferKindId, Arc<KindDescriptor>>,
    open_counts: HashMap<BufferKindId, usize>,
    #[cfg(feature = "plugins")]
    next_runtime_id: u32,
}

impl BufferKindRegistry {
    #[must_use]
    fn new() -> Self {
        Self {
            names: HashMap::new(),
            descriptors: HashMap::new(),
            open_counts: HashMap::new(),
            #[cfg(feature = "plugins")]
            next_runtime_id: BufferKindId::FIRST_RUNTIME_ID,
        }
    }

    /// # Panics
    ///
    /// Panics if built-in registration fails; the built-in set is fixed, so this
    /// does not happen in practice.
    #[must_use]
    pub(crate) fn with_builtins() -> Self {
        let mut reg = Self::new();
        reg.register_builtins()
            .expect("built-in registration must not fail");
        reg
    }

    /// # Errors
    ///
    /// Returns `NotBuiltinId` for a non-builtin id, `AlreadyRegistered` if the id is
    /// taken, or `DuplicateName` if the name is taken.
    fn register_builtin(
        &mut self,
        descriptor: KindDescriptor,
    ) -> Result<Arc<KindDescriptor>, RegistryError> {
        if !descriptor.id.is_builtin() {
            return Err(RegistryError::NotBuiltinId(descriptor.id));
        }
        if self.descriptors.contains_key(&descriptor.id) {
            return Err(RegistryError::AlreadyRegistered(descriptor.id));
        }
        if self.names.contains_key(&descriptor.name) {
            return Err(RegistryError::DuplicateName(descriptor.name.to_string()));
        }

        let id = descriptor.id;
        let name = descriptor.name.clone();
        let arc = Arc::new(descriptor);
        self.descriptors.insert(id, Arc::clone(&arc));
        self.names.insert(name, id);
        Ok(arc)
    }

    /// # Errors
    ///
    /// Returns `DuplicateName` if the name is taken, `IdExhausted` if the runtime id
    /// counter overflows, `ZeroId` if the allocated id is zero, or `InvalidId` if the
    /// builder returns a descriptor with a different id.
    #[cfg(feature = "plugins")]
    pub(crate) fn register_runtime(
        &mut self,
        name: &str,
        builder: impl FnOnce(BufferKindId) -> KindDescriptor,
    ) -> Result<Arc<KindDescriptor>, RegistryError> {
        if self.names.contains_key(name) {
            return Err(RegistryError::DuplicateName(name.to_string()));
        }

        let id_val = self.next_runtime_id;
        self.next_runtime_id = self
            .next_runtime_id
            .checked_add(1)
            .ok_or(RegistryError::IdExhausted)?;
        let nz = NonZeroU32::new(id_val).ok_or(RegistryError::ZeroId)?;
        let id = BufferKindId(nz);

        let descriptor = builder(id);
        if descriptor.id != id {
            return Err(RegistryError::InvalidId(descriptor.id));
        }

        let arc = Arc::new(descriptor);
        self.descriptors.insert(id, Arc::clone(&arc));
        self.names.insert(name.into(), id);
        Ok(arc)
    }

    #[must_use]
    pub(crate) fn get_by_id(&self, id: BufferKindId) -> Option<Arc<KindDescriptor>> {
        self.descriptors.get(&id).cloned()
    }

    #[must_use]
    #[cfg(feature = "plugins")]
    pub(crate) fn get_by_name(&self, name: &str) -> Option<Arc<KindDescriptor>> {
        self.names.get(name).and_then(|id| self.get_by_id(*id))
    }

    #[must_use]
    #[cfg(feature = "plugins")]
    pub(crate) fn id_by_name(&self, name: &str) -> Option<BufferKindId> {
        self.names.get(name).copied()
    }

    pub(crate) fn increment_open_count(&mut self, id: BufferKindId) {
        *self.open_counts.entry(id).or_insert(0) += 1;
    }

    pub(crate) fn decrement_open_count(&mut self, id: BufferKindId) -> usize {
        match self.open_counts.entry(id) {
            Entry::Occupied(mut entry) => {
                let count = entry.get_mut();
                *count = count.saturating_sub(1);
                let remaining = *count;
                if remaining == 0 {
                    entry.remove();
                    if let Some(desc) = self.descriptors.get(&id) {
                        if desc.is_tombstone() {
                            self.descriptors.remove(&id);
                        }
                    }
                }
                remaining
            }
            Entry::Vacant(_) => 0,
        }
    }

    #[must_use]
    #[cfg(feature = "plugins")]
    fn open_count(&self, id: BufferKindId) -> usize {
        self.open_counts.get(&id).copied().unwrap_or(0)
    }

    #[cfg(feature = "plugins")]
    fn tombstone_descriptor(
        &mut self,
        id: BufferKindId,
        reason: String,
    ) -> Option<Arc<KindDescriptor>> {
        let active = Arc::clone(self.descriptors.get(&id)?);
        let tombstone = Arc::new(active.to_tombstone(reason));

        if self.open_count(id) == 0 {
            self.descriptors.remove(&id);
            if self.names.get(active.name()).copied() == Some(id) {
                self.names.remove(active.name());
            }
            None
        } else {
            self.descriptors.insert(id, Arc::clone(&tombstone));
            if self.names.get(active.name()).copied() == Some(id) {
                self.names.remove(active.name());
            }
            Some(tombstone)
        }
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn retire_plugin(
        &mut self,
        plugin_id: NonZeroU32,
        generation: NonZeroU32,
        reason: &str,
    ) -> Vec<BufferKindId> {
        let target_owner = DescriptorOwner::Plugin {
            plugin_id,
            generation,
        };

        let ids_to_retire: Vec<BufferKindId> = self
            .descriptors
            .iter()
            .filter(|(_, desc)| desc.owner == target_owner && !desc.is_tombstone())
            .map(|(id, _)| *id)
            .collect();

        for &id in &ids_to_retire {
            self.tombstone_descriptor(id, reason.to_string());
        }

        ids_to_retire
    }

    /// # Errors
    ///
    /// Returns the first registration error from the built-in groups; the built-in set
    /// is fixed, so this does not occur in practice.
    fn register_builtins(&mut self) -> Result<(), RegistryError> {
        self.register_core_builtins()?;
        self.register_view_builtins()?;
        self.register_git_status_builtins()?;
        self.register_git_history_builtins()?;
        self.register_panel_builtins()
    }

    fn register_core_builtins(&mut self) -> Result<(), RegistryError> {
        self.register_builtin(KindDescriptor {
            id: BufferKindId::FILE,
            name: "file".into(),
            policies: BufferPolicies::file_default(),
            action_dispatch: ActionDispatch::Disabled,
            save_dispatch: SaveDispatch::File,
            display_name: DisplayNameStrategy::FileName,
            help_lines: None,
            on_close: CloseHandler::NOOP,
            reload_dispatch: ReloadDispatch::File,
            #[cfg(any(debug_assertions, test, feature = "plugins"))]
            state_key: FILE_STATE_KEY.id(),
            #[cfg(feature = "plugins")]
            owner: DescriptorOwner::BuiltIn,
            tombstone: None,
        })?;

        self.register_builtin(KindDescriptor {
            id: BufferKindId::TERMINAL,
            name: "terminal".into(),
            policies: BufferPolicies {
                read_only: ReadOnlyPolicy::FixedWritable,
                close: ClosePolicy::DiscardDirty,
                structural_edit: StructuralEditPolicy::FreeText,
                ghost_cut: GhostCutPolicy::Deny,
                input: InputPolicy::TerminalRaw,
                projection: TextProjectionPolicy::ScreenGrid,
                navigation: NavigationPolicy::Text,
                language_services: LanguageServicesPolicy::ProcessBacked,
                key_fallback: KeyFallback::None,
            },
            action_dispatch: ActionDispatch::Disabled,
            save_dispatch: SaveDispatch::Disabled,
            display_name: DisplayNameStrategy::Terminal,
            help_lines: None,
            on_close: CloseHandler::NOOP,
            reload_dispatch: ReloadDispatch::Unsupported,
            #[cfg(any(debug_assertions, test, feature = "plugins"))]
            state_key: TERMINAL_STATE_KEY.id(),
            #[cfg(feature = "plugins")]
            owner: DescriptorOwner::BuiltIn,
            tombstone: None,
        })?;

        self.register_builtin(KindDescriptor {
            id: BufferKindId::DIRECTORY,
            name: "directory".into(),
            policies: BufferPolicies {
                read_only: ReadOnlyPolicy::DocumentOverride,
                close: ClosePolicy::ConfirmDirty,
                ..BufferPolicies::read_only_panel()
            },
            action_dispatch: ActionDispatch::Native(table::DIRECTORY_ACTIONS),
            save_dispatch: SaveDispatch::Directory,
            display_name: DisplayNameStrategy::FileName,
            help_lines: None,
            on_close: CloseHandler::NOOP,
            reload_dispatch: ReloadDispatch::Directory,
            #[cfg(any(debug_assertions, test, feature = "plugins"))]
            state_key: DIRECTORY_STATE_KEY.id(),
            #[cfg(feature = "plugins")]
            owner: DescriptorOwner::BuiltIn,
            tombstone: None,
        })?;

        self.register_builtin(KindDescriptor {
            id: BufferKindId::UNDO_TREE,
            name: "undotree".into(),
            policies: BufferPolicies::read_only_panel(),
            action_dispatch: ActionDispatch::Native(table::UNDOTREE_ACTIONS),
            save_dispatch: SaveDispatch::Reject,
            display_name: DisplayNameStrategy::Label("[UndoTree]".into()),
            help_lines: None,
            on_close: CloseHandler::NOOP,
            reload_dispatch: ReloadDispatch::UndoTree,
            #[cfg(any(debug_assertions, test, feature = "plugins"))]
            state_key: UNDO_TREE_STATE_KEY.id(),
            #[cfg(feature = "plugins")]
            owner: DescriptorOwner::BuiltIn,
            tombstone: None,
        })?;

        self.register_builtin(KindDescriptor {
            id: BufferKindId::MESSAGES,
            name: "messages".into(),
            policies: BufferPolicies {
                structural_edit: StructuralEditPolicy::PreserveRows,
                ghost_cut: GhostCutPolicy::Deny,
                ..BufferPolicies::writable_scratch_text()
            },
            action_dispatch: ActionDispatch::Native(table::MESSAGES_ACTIONS),
            save_dispatch: SaveDispatch::Reject,
            display_name: DisplayNameStrategy::Label("[Messages]".into()),
            help_lines: None,
            on_close: CloseHandler::NOOP,
            reload_dispatch: ReloadDispatch::Messages,
            #[cfg(any(debug_assertions, test, feature = "plugins"))]
            state_key: MESSAGES_STATE_KEY.id(),
            #[cfg(feature = "plugins")]
            owner: DescriptorOwner::BuiltIn,
            tombstone: None,
        })?;
        Ok(())
    }

    fn register_view_builtins(&mut self) -> Result<(), RegistryError> {
        self.register_builtin(KindDescriptor {
            id: BufferKindId::CLIPBOARD,
            name: "clipboard".into(),
            policies: BufferPolicies {
                read_only: ReadOnlyPolicy::FixedWritable,
                close: ClosePolicy::ConfirmDirty,
                ..BufferPolicies::read_only_list()
            },
            action_dispatch: ActionDispatch::Native(table::CLIPBOARD_ACTIONS),
            save_dispatch: SaveDispatch::Clipboard,
            display_name: DisplayNameStrategy::Label("[Clipboard]".into()),
            help_lines: None,
            on_close: CloseHandler::NOOP,
            reload_dispatch: ReloadDispatch::Clipboard,
            #[cfg(any(debug_assertions, test, feature = "plugins"))]
            state_key: CLIPBOARD_STATE_KEY.id(),
            #[cfg(feature = "plugins")]
            owner: DescriptorOwner::BuiltIn,
            tombstone: None,
        })?;

        self.register_builtin(KindDescriptor {
            id: BufferKindId::CLIPBOARD_ENTRY,
            name: "clipboard_entry".into(),
            policies: BufferPolicies::writable_scratch_text(),
            action_dispatch: ActionDispatch::Native(table::CLIPBOARD_ENTRY_ACTIONS),
            save_dispatch: SaveDispatch::ClipboardEntry,
            display_name: DisplayNameStrategy::Label("[Clipboard:entry]".into()),
            help_lines: None,
            on_close: CloseHandler::NOOP,
            reload_dispatch: ReloadDispatch::Unsupported,
            #[cfg(any(debug_assertions, test, feature = "plugins"))]
            state_key: CLIPBOARD_ENTRY_STATE_KEY.id(),
            #[cfg(feature = "plugins")]
            owner: DescriptorOwner::BuiltIn,
            tombstone: None,
        })?;

        self.register_builtin(KindDescriptor {
            id: BufferKindId::LOCATION_LIST,
            name: "location_list".into(),
            policies: BufferPolicies::read_only_list(),
            action_dispatch: ActionDispatch::Native(table::LOCATION_LIST_ACTIONS),
            save_dispatch: SaveDispatch::Reject,
            display_name: DisplayNameStrategy::Label("[Locations]".into()),
            help_lines: None,
            on_close: CloseHandler::NOOP,
            reload_dispatch: ReloadDispatch::Unsupported,
            #[cfg(any(debug_assertions, test, feature = "plugins"))]
            state_key: LOCATION_LIST_STATE_KEY.id(),
            #[cfg(feature = "plugins")]
            owner: DescriptorOwner::BuiltIn,
            tombstone: None,
        })?;

        self.register_builtin(KindDescriptor {
            id: BufferKindId::REGIONS,
            name: "regions".into(),
            policies: BufferPolicies::read_only_list(),
            action_dispatch: ActionDispatch::Native(table::REGIONS_ACTIONS),
            save_dispatch: SaveDispatch::Reject,
            display_name: DisplayNameStrategy::Label("[Regions]".into()),
            help_lines: None,
            on_close: CloseHandler::NOOP,
            reload_dispatch: ReloadDispatch::Unsupported,
            #[cfg(any(debug_assertions, test, feature = "plugins"))]
            state_key: REGIONS_STATE_KEY.id(),
            #[cfg(feature = "plugins")]
            owner: DescriptorOwner::BuiltIn,
            tombstone: None,
        })?;

        self.register_builtin(KindDescriptor {
            id: BufferKindId::SCRATCH,
            name: "scratch".into(),
            policies: BufferPolicies {
                read_only: ReadOnlyPolicy::DocumentOverride,
                close: ClosePolicy::DiscardDirty,
                ..BufferPolicies::writable_scratch_text()
            },
            action_dispatch: ActionDispatch::Disabled,
            save_dispatch: SaveDispatch::Disabled,
            display_name: DisplayNameStrategy::KindName,
            help_lines: None,
            on_close: CloseHandler::NOOP,
            reload_dispatch: ReloadDispatch::Unsupported,
            #[cfg(any(debug_assertions, test, feature = "plugins"))]
            state_key: SCRATCH_STATE_KEY.id(),
            #[cfg(feature = "plugins")]
            owner: DescriptorOwner::BuiltIn,
            tombstone: None,
        })?;
        Ok(())
    }

    fn register_git_status_builtins(&mut self) -> Result<(), RegistryError> {
        let status_help: Vec<String> = vec![
            "Git Status".into(),
            String::new(),
            "g?      help".into(),
            "s       stage".into(),
            "u       unstage".into(),
            "-       toggle stage".into(),
            "X       discard".into(),
            "=       toggle diff".into(),
            "]c [c   next/prev hunk".into(),
            "<CR>    expand / open Log (on HEAD line)".into(),
            "b       blame file".into(),
            "r       rebase onto upstream".into(),
            "cc      commit".into(),
            "ca cw   amend".into(),
            "cf      fixup!".into(),
            "j k     move".into(),
        ];
        self.register_builtin(KindDescriptor {
            id: BufferKindId::GIT_STATUS,
            name: "git_status".into(),
            policies: BufferPolicies::read_only_panel(),
            action_dispatch: ActionDispatch::Native(table::GIT_STATUS_ACTIONS),
            save_dispatch: SaveDispatch::Reject,
            display_name: DisplayNameStrategy::Label("[Git Status]".into()),
            help_lines: Some(status_help.into()),
            on_close: CloseHandler::NOOP,
            reload_dispatch: ReloadDispatch::Git,
            #[cfg(any(debug_assertions, test, feature = "plugins"))]
            state_key: GIT_STATUS_STATE_KEY.id(),
            #[cfg(feature = "plugins")]
            owner: DescriptorOwner::BuiltIn,
            tombstone: None,
        })?;

        self.register_builtin(KindDescriptor {
            id: BufferKindId::GIT_COMMIT_MESSAGE,
            name: "git_commit_message".into(),
            policies: BufferPolicies::writable_scratch_text(),
            action_dispatch: ActionDispatch::Disabled,
            save_dispatch: SaveDispatch::GitCommitMessage,
            display_name: DisplayNameStrategy::Label("[Git Commit]".into()),
            help_lines: None,
            on_close: CloseHandler::NOOP,
            reload_dispatch: ReloadDispatch::Unsupported,
            #[cfg(any(debug_assertions, test, feature = "plugins"))]
            state_key: GIT_COMMIT_MESSAGE_STATE_KEY.id(),
            #[cfg(feature = "plugins")]
            owner: DescriptorOwner::BuiltIn,
            tombstone: None,
        })?;
        Ok(())
    }

    fn register_git_history_builtins(&mut self) -> Result<(), RegistryError> {
        let blame_help: Vec<String> = vec![
            "Git Blame".into(),
            String::new(),
            "g?      help".into(),
            "<CR>    blame parent".into(),
            "<BS>    blame next revision".into(),
            "<Esc>   close".into(),
        ];
        self.register_builtin(KindDescriptor {
            id: BufferKindId::GIT_BLAME,
            name: "git_blame".into(),
            policies: BufferPolicies::read_only_panel(),
            action_dispatch: ActionDispatch::Native(table::GIT_BLAME_ACTIONS),
            save_dispatch: SaveDispatch::Reject,
            display_name: DisplayNameStrategy::Label("[Git Blame]".into()),
            help_lines: Some(blame_help.into()),
            on_close: CloseHandler::NOOP,
            reload_dispatch: ReloadDispatch::Git,
            #[cfg(any(debug_assertions, test, feature = "plugins"))]
            state_key: GIT_BLAME_STATE_KEY.id(),
            #[cfg(feature = "plugins")]
            owner: DescriptorOwner::BuiltIn,
            tombstone: None,
        })?;

        let log_help: Vec<String> = vec![
            "Git Log".into(),
            String::new(),
            "g?      help".into(),
            "<CR> =  toggle show".into(),
            "r       rebase from here".into(),
            "j k     move".into(),
        ];
        self.register_builtin(KindDescriptor {
            id: BufferKindId::GIT_LOG,
            name: "git_log".into(),
            policies: BufferPolicies::read_only_panel(),
            action_dispatch: ActionDispatch::Native(table::GIT_LOG_ACTIONS),
            save_dispatch: SaveDispatch::Reject,
            display_name: DisplayNameStrategy::Label("[Git Log]".into()),
            help_lines: Some(log_help.into()),
            on_close: CloseHandler::NOOP,
            reload_dispatch: ReloadDispatch::Git,
            #[cfg(any(debug_assertions, test, feature = "plugins"))]
            state_key: GIT_LOG_STATE_KEY.id(),
            #[cfg(feature = "plugins")]
            owner: DescriptorOwner::BuiltIn,
            tombstone: None,
        })?;

        self.register_builtin(KindDescriptor {
            id: BufferKindId::GIT_OUTPUT,
            name: "git_output".into(),
            policies: BufferPolicies::read_only_panel(),
            action_dispatch: ActionDispatch::Disabled,
            save_dispatch: SaveDispatch::Reject,
            display_name: DisplayNameStrategy::Label("[Git]".into()),
            help_lines: None,
            on_close: CloseHandler::NOOP,
            reload_dispatch: ReloadDispatch::Git,
            #[cfg(any(debug_assertions, test, feature = "plugins"))]
            state_key: GIT_OUTPUT_STATE_KEY.id(),
            #[cfg(feature = "plugins")]
            owner: DescriptorOwner::BuiltIn,
            tombstone: None,
        })?;

        let rebase_help: Vec<String> = vec![
            "Git Rebase Todo".into(),
            String::new(),
            "g?      help".into(),
            "K J     move commit up/down".into(),
            "p       pick".into(),
            "s       squash".into(),
            "f       fixup".into(),
            "e       edit".into(),
            "dd      drop".into(),
            "c r     reword (opens message editor)".into(),
            "<CR> =  toggle body preview".into(),
            "X       abort".into(),
            ":w      run".into(),
        ];
        self.register_builtin(KindDescriptor {
            id: BufferKindId::GIT_REBASE_TODO,
            name: "git_rebase_todo".into(),
            policies: BufferPolicies {
                close: ClosePolicy::ConfirmDirty,
                ..BufferPolicies::read_only_panel()
            },
            action_dispatch: ActionDispatch::Disabled,
            save_dispatch: SaveDispatch::GitRebaseTodo,
            display_name: DisplayNameStrategy::Label("[Git Rebase Todo]".into()),
            help_lines: Some(rebase_help.into()),
            on_close: CloseHandler::NOOP,
            reload_dispatch: ReloadDispatch::Unsupported,
            #[cfg(any(debug_assertions, test, feature = "plugins"))]
            state_key: GIT_REBASE_TODO_STATE_KEY.id(),
            #[cfg(feature = "plugins")]
            owner: DescriptorOwner::BuiltIn,
            tombstone: None,
        })?;
        Ok(())
    }

    fn register_panel_builtins(&mut self) -> Result<(), RegistryError> {
        self.register_builtin(KindDescriptor {
            id: BufferKindId::BUFFER_LIST,
            name: "buffer_list".into(),
            policies: BufferPolicies::read_only_panel(),
            action_dispatch: ActionDispatch::Native(table::BUFFER_LIST_ACTIONS),
            save_dispatch: SaveDispatch::Reject,
            display_name: DisplayNameStrategy::Label("[Buffers]".into()),
            help_lines: None,
            on_close: CloseHandler::NOOP,
            reload_dispatch: ReloadDispatch::BufferList,
            #[cfg(any(debug_assertions, test, feature = "plugins"))]
            state_key: BUFFER_LIST_STATE_KEY.id(),
            #[cfg(feature = "plugins")]
            owner: DescriptorOwner::BuiltIn,
            tombstone: None,
        })?;

        self.register_builtin(KindDescriptor {
            id: BufferKindId::REGISTERS,
            name: "registers".into(),
            policies: BufferPolicies {
                ghost_cut: GhostCutPolicy::Deny,
                ..BufferPolicies::writable_scratch_text()
            },
            action_dispatch: ActionDispatch::Disabled,
            save_dispatch: SaveDispatch::Registers,
            display_name: DisplayNameStrategy::Label("[Registers]".into()),
            help_lines: None,
            on_close: CloseHandler::NOOP,
            reload_dispatch: ReloadDispatch::Registers,
            #[cfg(any(debug_assertions, test, feature = "plugins"))]
            state_key: REGISTERS_STATE_KEY.id(),
            #[cfg(feature = "plugins")]
            owner: DescriptorOwner::BuiltIn,
            tombstone: None,
        })?;

        let undo_file_view_help: Vec<String> = vec![
            "Persisted Undo File".into(),
            String::new(),
            "Read-only view of a `.undo` file's history.".into(),
        ];
        self.register_builtin(KindDescriptor {
            id: BufferKindId::UNDO_FILE_VIEW,
            name: "undo_file_view".into(),
            policies: BufferPolicies::read_only_list(),
            action_dispatch: ActionDispatch::Disabled,
            save_dispatch: SaveDispatch::Reject,
            display_name: DisplayNameStrategy::FileName,
            help_lines: Some(undo_file_view_help.into()),
            on_close: CloseHandler::NOOP,
            reload_dispatch: ReloadDispatch::UndoFileView,
            #[cfg(any(debug_assertions, test, feature = "plugins"))]
            state_key: UNDO_FILE_VIEW_STATE_KEY.id(),
            #[cfg(feature = "plugins")]
            owner: DescriptorOwner::BuiltIn,
            tombstone: None,
        })?;

        let image_view_help: Vec<String> = vec![
            "Image".into(),
            String::new(),
            "Read-only image, drawn with sixel graphics.".into(),
            ":e      show raw bytes (:e again for the picture)".into(),
        ];
        self.register_builtin(KindDescriptor {
            id: BufferKindId::IMAGE_VIEW,
            name: "image_view".into(),
            policies: BufferPolicies::read_only_list(),
            action_dispatch: ActionDispatch::Disabled,
            save_dispatch: SaveDispatch::Reject,
            display_name: DisplayNameStrategy::FileName,
            help_lines: Some(image_view_help.into()),
            on_close: CloseHandler::NOOP,
            reload_dispatch: ReloadDispatch::ImageAsText,
            #[cfg(any(debug_assertions, test, feature = "plugins"))]
            state_key: IMAGE_VIEW_STATE_KEY.id(),
            #[cfg(feature = "plugins")]
            owner: DescriptorOwner::BuiltIn,
            tombstone: None,
        })?;

        self.register_builtin(KindDescriptor {
            id: BufferKindId::FILE_PREVIEW,
            name: "file_preview".into(),
            policies: BufferPolicies {
                read_only: ReadOnlyPolicy::FixedReadOnly,
                close: ClosePolicy::DiscardDirty,
                language_services: LanguageServicesPolicy::Virtual,
                ..BufferPolicies::file_default()
            },
            action_dispatch: ActionDispatch::Disabled,
            save_dispatch: SaveDispatch::Reject,
            display_name: DisplayNameStrategy::FileName,
            help_lines: None,
            on_close: CloseHandler::NOOP,
            reload_dispatch: ReloadDispatch::Unsupported,
            #[cfg(any(debug_assertions, test, feature = "plugins"))]
            state_key: FILE_STATE_KEY.id(),
            #[cfg(feature = "plugins")]
            owner: DescriptorOwner::BuiltIn,
            tombstone: None,
        })?;

        Ok(())
    }
}

impl Default for BufferKindRegistry {
    fn default() -> Self {
        Self::new()
    }
}

static BUILTIN_REGISTRY: LazyLock<BufferKindRegistry> =
    LazyLock::new(BufferKindRegistry::with_builtins);

/// # Panics
///
/// Panics if `id` is not registered in the built-in registry.
pub(crate) fn builtin_descriptor(id: BufferKindId) -> Arc<KindDescriptor> {
    BUILTIN_REGISTRY
        .get_by_id(id)
        .expect("built-in descriptor must be registered")
}
