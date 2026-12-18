//! Data snapshots passed to/from the Lua host. Kept mlua-free so editor code
//! can construct and pass them regardless of whether `plugins` is enabled.

/// Undo/redo availability for the Lua host; two named flags instead of four bools.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct HistoryAvailability {
    pub(crate) can_undo: bool,
    pub(crate) can_redo: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct BufEntry {
    pub(crate) id: usize,
    pub(crate) name: String,
    pub(crate) is_current: bool,
    pub(crate) path: Option<String>,
    pub(crate) is_read_only: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct AnnotationView {
    pub(crate) id: u64,
    /// Cloning this Arc avoids allocating a string per annotation.
    pub(crate) kind: std::sync::Arc<str>,
    /// Owner tag, always one of a fixed literal set (`AnnotationOwner::as_str`),
    /// so no allocation is needed to carry it here.
    pub(crate) owner: &'static str,
    pub(crate) plugin: Option<std::sync::Arc<str>>,
    pub(crate) namespace: Option<std::sync::Arc<str>>,
    /// "point", "range", or "line".
    pub(crate) anchor: &'static str,
    /// Byte offset (point/range start) or line number (line anchor).
    pub(crate) start: usize,
    /// Range end byte offset; equals `start` for point/line anchors.
    pub(crate) end: usize,
    pub(crate) payload: crate::annotations::value::Value,
    pub(crate) visible: bool,
    pub(crate) interactive: bool,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct BufMeta {
    pub(crate) kind: String,
    pub(crate) cursor: (usize, usize),
    pub(crate) filetype: Option<String>,
    pub(crate) file_path: Option<String>,
    pub(crate) history: HistoryAvailability,
    pub(crate) is_dirty: bool,
    pub(crate) edit_policy: crate::document::ops::EditPolicy,
}

pub(crate) struct BufAnnotations {
    pub(crate) views: Vec<AnnotationView>,
    pub(crate) next_id: u64,
}

#[derive(Default)]
pub(crate) struct BufUpdate {
    pub(crate) text: Option<crate::buffer::TextBuffer>,
    pub(crate) meta: Option<BufMeta>,
    pub(crate) options: Option<crate::document::definitions::DocumentOptions>,
    pub(crate) annotations: Option<BufAnnotations>,
    pub(crate) selection: Option<Vec<crate::selection::Region>>,
    pub(crate) location_list: Option<Vec<crate::document::LocationEntry>>,
    pub(crate) location_list_updated: bool,
}

/// A lightweight entry for the `rift.windows.list()` snapshot.
#[derive(Debug, Clone)]
pub(crate) struct WinEntry {
    pub(crate) id: u64,
    pub(crate) buf: usize,
    pub(crate) row: usize,
    pub(crate) col: usize,
    pub(crate) rows: usize,
    pub(crate) cols: usize,
    pub(crate) top: usize,
    pub(crate) left: usize,
    pub(crate) visible_rows: usize,
    pub(crate) cursor: usize,
    pub(crate) follows_buffer: bool,
    pub(crate) top_visual: usize,
    pub(crate) wrap_supported: bool,
    pub(crate) eol_rows: std::sync::Arc<[usize]>,
    pub(crate) non_lsp_eol_rows: std::sync::Arc<[usize]>,
    pub(crate) visible_cols: usize,
    pub(crate) leading: std::sync::Arc<[(usize, usize)]>,
    pub(crate) options: crate::split::window::WindowOptions,
}

pub(crate) type RingEntry = (String, &'static str);

pub(crate) type RegisterEntry = (char, String, &'static str);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct SyncKeys {
    pub(crate) user_settings: Option<u64>,
    pub(crate) buf_list: Option<u64>,
    pub(crate) win_list: Option<u64>,
    pub(crate) lsp_diagnostics: Option<u64>,
    pub(crate) lsp_clients: Option<u64>,
    pub(crate) buffer_vars: Option<u64>,
    pub(crate) clipboard_ring: Option<u64>,
    pub(crate) registers: Option<u64>,
    #[cfg(feature = "terminal_emulation")]
    pub(crate) terminals: Option<u64>,
}

/// `normalized_uri` -> `(line, col, severity, message)`.
pub(crate) type LspDiagnosticsSnapshot =
    std::collections::HashMap<String, Vec<(u32, u32, u32, String)>>;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct LspClientInfo {
    pub(crate) id: u64,
    pub(crate) name: String,
    pub(crate) language: String,
    pub(crate) root: Option<String>,
    pub(crate) capabilities: Vec<&'static str>,
    pub(crate) state: &'static str,
    pub(crate) encoding: &'static str,
    pub(crate) buffers: Vec<u64>,
}

/// Everything the Lua host takes before one dispatch. One value keeps the
/// real host, the plugins-off stub, and `PluginHost` on a single signature.
#[derive(Default)]
pub(crate) struct StateUpdate<'a> {
    pub(crate) buf_id: usize,
    pub(crate) bufs: Option<Vec<(u64, BufUpdate)>>,
    pub(crate) creation_ids: Vec<u64>,
    pub(crate) mode: &'a str,
    pub(crate) window_size: (u16, u16),
    pub(crate) search_pattern: Option<String>,
    pub(crate) scroll: (usize, usize),
    pub(crate) focused_win_id: u64,
    pub(crate) win_ids: Vec<u64>,
    pub(crate) previous_win_id: Option<u64>,
    pub(crate) keys: SyncKeys,
    pub(crate) buf_list: Option<Vec<BufEntry>>,
    pub(crate) win_list: Option<Vec<WinEntry>>,
    pub(crate) win_layout: Option<crate::split::tree::SplitNode>,
    pub(crate) lsp_diagnostics: Option<LspDiagnosticsSnapshot>,
    pub(crate) lsp_clients: Option<Vec<LspClientInfo>>,
    pub(crate) buffer_vars: Option<
        std::collections::HashMap<
            u64,
            std::collections::HashMap<String, crate::annotations::value::Value>,
        >,
    >,
    pub(crate) user_settings: Option<crate::state::UserSettings>,
    pub(crate) clipboard_ring: Option<Vec<RingEntry>>,
    pub(crate) registers: Option<Vec<RegisterEntry>>,
    #[cfg(feature = "terminal_emulation")]
    pub(crate) terminals: Option<Vec<(u64, crate::term::terminal::TerminalLive)>>,
    #[cfg(feature = "treesitter")]
    pub(crate) syntax: Option<Vec<(u64, Option<crate::syntax::snapshot::BufferSyntax>)>>,
}
