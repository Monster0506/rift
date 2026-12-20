mod actions;
mod annotations_ops;

#[cfg(all(test, feature = "terminal_emulation"))]
mod terminal_tests;

mod command_exec;
mod command_line_handler;
mod completion;
mod context_impl;
mod document_ops;
mod explorer;
mod file_ops;
mod git_blame;
mod git_gutter;
mod git_log;
mod git_query;
mod git_rebase;
mod git_status;
mod handle_action;
mod history;
mod init;
#[cfg(any(debug_assertions, test))]
mod invariants;
mod jobs;
#[cfg(feature = "lsp")]
mod lsp_ops;
mod marks;
mod mode_mgmt;
mod multi_region;
mod operators;
pub(crate) mod ops;
#[cfg(feature = "plugins")]
pub(crate) use ops::EditorEvent;
mod panel_handlers;
mod pending_grammar;
#[cfg(feature = "plugins")]
mod plugin_jobs;
#[cfg(all(feature = "plugins", feature = "lsp"))]
mod plugin_lsp;
#[cfg(feature = "plugins")]
mod plugin_ops;
#[cfg(all(feature = "plugins", feature = "terminal_emulation"))]
mod plugin_terminals;
#[cfg(feature = "plugins")]
mod plugin_ui;
pub(crate) mod rendering;
mod replace_mode;
mod run_loop;
mod scheduler;
mod text_object_input;
mod undo_persist;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod target_contract_tests;

#[cfg(test)]
mod split_move_tests;

#[cfg(test)]
mod split_nav_stress_tests;

#[cfg(test)]
mod insert_typing_stress_tests;

#[cfg(test)]
mod git_gutter_tests;

#[cfg(test)]
mod git_rebase_tests;

#[cfg(test)]
mod git_status_tests;

use crate::command_line::commands::parser::CommandParser;
use crate::command_line::settings::registry::SettingsRegistry;
use crate::document::{Document, DocumentId};
use crate::dot_repeat::DotRepeat;
use crate::keymap::KeyMap;

use crate::mode::Mode;
use crate::split::tree::SplitTree;
use crate::state::{State, UserSettings};
use crate::term::TerminalBackend;
#[cfg(any(feature = "plugins", feature = "lsp", feature = "treesitter"))]
use std::sync::Arc;

#[cfg(feature = "plugins")]
fn plugin_dirs() -> Vec<std::path::PathBuf> {
    #[cfg(not(test))]
    let runtime = std::env::var("CARGO_MANIFEST_DIR").ok().map(|manifest| {
        std::path::PathBuf::from(manifest)
            .join("runtime")
            .join("plugins")
    });
    #[cfg(test)]
    let runtime: Option<std::path::PathBuf> = None;
    runtime
        .into_iter()
        .chain(std::iter::once(crate::paths::rift_dir().join("plugins")))
        .collect()
}

fn resolve_wrap_params(
    doc: &Document,
    window_wrap: Option<&crate::document::definitions::WrapMode>,
    content_width: usize,
    global_soft_wrap: bool,
    global_wrap_width: Option<usize>,
) -> Option<(usize, usize)> {
    if doc.projection() != crate::document::runtime::TextProjectionPolicy::PlainText {
        return None;
    }
    doc.options()
        .view_wrap_width(
            window_wrap,
            content_width,
            global_soft_wrap,
            global_wrap_width,
        )
        .map(|width| (width, doc.options().tab_width()))
}

fn window_wrap_params(
    doc: &Document,
    window: Option<&crate::split::window::Window>,
    content_width: usize,
    settings: &crate::state::UserSettings,
) -> Option<(usize, usize)> {
    resolve_wrap_params(
        doc,
        window.and_then(|window| window.options.wrap.as_ref()),
        content_width,
        settings.soft_wrap(),
        settings.wrap_width(),
    )
}

#[derive(Clone)]
struct ClipboardPanelRegister {
    clip: crate::clipboard::Clip,
    rows: Option<Vec<crate::clipboard::Clip>>,
}

#[cfg(test)]
fn resolve_display_map(
    doc: &Document,
    content_width: usize,
    global_soft_wrap: bool,
    global_wrap_width: Option<usize>,
) -> Option<crate::wrap::DisplayMap> {
    let (w, tab_width) = resolve_wrap_params(
        doc,
        None,
        content_width,
        global_soft_wrap,
        global_wrap_width,
    )?;
    Some(crate::wrap::DisplayMap::build(doc.buffer(), w, tab_width))
}

pub struct Editor<T: TerminalBackend> {
    pub(crate) term: T,
    document_manager: crate::document::manager::DocumentManager,
    buffer_kinds: crate::document::runtime::BufferKindRegistry,
    render_system: crate::render::system::RenderSystem,
    current_mode: Mode,
    exit_state: ops::quit::ExitState,
    state: State,
    command_parser: CommandParser,
    settings_registry: SettingsRegistry<UserSettings>,
    document_settings_registry: SettingsRegistry<crate::document::definitions::DocumentOptions>,
    #[cfg(any(feature = "plugins", feature = "lsp", feature = "treesitter"))]
    language_loader: Arc<crate::syntax::loader::LanguageLoader>,
    pub(crate) job_manager: crate::job_manager::JobManager,
    scheduler: scheduler::Scheduler,
    keymap: KeyMap,
    #[cfg(feature = "plugins")]
    buffer_keymaps: std::collections::HashMap<DocumentId, KeyMap>,
    #[cfg(feature = "plugins")]
    modified_reported: std::collections::HashMap<DocumentId, bool>,
    #[cfg(feature = "plugins")]
    cmdline_reported: Option<String>,
    #[cfg(all(feature = "plugins", feature = "lsp"))]
    lsp_attached: std::collections::HashMap<DocumentId, u64>,
    split_tree: SplitTree,
    input: pending_grammar::InputState,
    replace_originals: Vec<replace_mode::ReplaceEntry>,
    region_build_recording: Vec<crate::action::Action>,
    expand_history: Vec<(usize, usize)>,
    display_map_cache: Vec<DisplayMapCacheEntry>,
    dot_repeat: DotRepeat,
    panel_layout: Option<PanelLayout>,
    last_notification_generation: u64,
    #[cfg(feature = "plugins")]
    plugin_host: crate::plugin::PluginHost,
    #[cfg(feature = "plugins")]
    plugin_jobs: std::collections::HashMap<u64, plugin_jobs::PluginJob>,
    #[cfg(feature = "plugins")]
    plugin_ui: plugin_ui::PluginUi,
    #[cfg(any(feature = "plugins", feature = "lsp"))]
    popup: crate::floating_window::popup::Popup,
    #[cfg(feature = "plugins")]
    plugin_floats: crate::floating_window::plugin_float::FloatStack,
    clipboard_ring: crate::clipboard::ClipboardRing,
    registers: crate::register::RegisterState,
    marks: marks::Marks,
    system_clipboard_cache: crate::clipboard::SystemClipboardCache,
    clipboard_panel_register: Option<ClipboardPanelRegister>,
    explorer_register: Option<explorer::ExplorerRegister>,
    post_paste_state: Option<PostPasteState>,
    file_load_jobs: std::collections::HashMap<usize, jobs::FileLoad>,
    #[cfg(feature = "lsp")]
    lsp_manager: crate::lsp::LspManager,
    #[cfg(feature = "lsp")]
    lsp_diagnostics: crate::tracked::Tracked<
        std::collections::BTreeMap<String, Vec<crate::lsp::protocol::LspDiagnostic>>,
    >,
    #[cfg(feature = "lsp")]
    lsp_ready_servers: std::collections::HashSet<String>,
    #[cfg(feature = "lsp")]
    rename_context: Option<(std::path::PathBuf, u32, u32)>,
    dispatch_registry: crate::annotations::registry::DispatchRegistry,
    kind_registry: crate::annotations::registry::KindRegistry,
    #[cfg(feature = "plugins")]
    hovered_annotation: Option<crate::annotations::AnnotationId>,
    #[cfg(feature = "plugins")]
    plugin_mutation_rounds: Option<usize>,
    #[cfg(feature = "plugins")]
    plugin_undo_groups: Vec<crate::document::DocumentId>,
    git_gutters: std::collections::HashMap<crate::document::DocumentId, git_gutter::GutterState>,
    split_motion: crate::split::layout::SplitMotion,
    split_frame: Option<crate::split::tree::SplitNode>,
    git_status_refresh_jobs: std::collections::HashMap<crate::document::DocumentId, usize>,
    search_highlights_synced: Option<(crate::document::DocumentId, u64, String)>,
    startup_first_paint: Option<crate::time::Instant>,
    #[cfg(feature = "plugins")]
    entered_document: DocumentId,
    #[cfg(feature = "plugins")]
    frame_events: Vec<EditorEvent>,
}

struct DisplayMapCacheEntry {
    ghost: bool,
    doc_id: DocumentId,
    revision: u64,
    buf_len: usize,
    content_width: usize,
    annotations_revision: u64,
    lsp_virtual_text: bool,
    map: Option<std::sync::Arc<crate::wrap::DisplayMap>>,
}

#[derive(Debug, Clone)]
struct PostPasteState {
    ring_index: usize,
    before: bool,
    original_cursor: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PanelKind {
    FileExplorer,
    UndoTree,
    Clipboard,
    #[cfg(feature = "lsp")]
    LocationList,
    Regions,
    BufferList,
}

#[derive(Debug, Clone)]
struct PanelLayout {
    kind: PanelKind,
    dir_win_id: crate::split::window::WindowId,
    preview_win_id: crate::split::window::WindowId,
    dir_doc_id: DocumentId,
    preview_doc_id: DocumentId,
    original_doc_id: DocumentId,
}

impl PanelLayout {
    fn contains_window(&self, window: crate::split::window::WindowId) -> bool {
        window == self.dir_win_id || window == self.preview_win_id
    }

    fn required_buffer(&self, window: crate::split::window::WindowId) -> Option<DocumentId> {
        if window == self.dir_win_id {
            Some(self.dir_doc_id)
        } else if window == self.preview_win_id && self.kind != PanelKind::BufferList {
            Some(self.preview_doc_id)
        } else {
            None
        }
    }

    fn requires_buffer(&self, id: DocumentId) -> bool {
        self.required_buffer(self.dir_win_id) == Some(id)
            || self.required_buffer(self.preview_win_id) == Some(id)
            || (self.kind == PanelKind::UndoTree && self.original_doc_id == id)
    }
}

impl<T: TerminalBackend> Drop for Editor<T> {
    fn drop(&mut self) {
        self.term.deinit();
    }
}
