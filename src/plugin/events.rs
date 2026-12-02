//! Editor events fired to the plugin host.

use crate::command_line::settings::descriptor::SettingValue;
use crate::document::DocumentId;
use crate::mode::Mode;
use crate::plugin::lua_value::lua_int;
use crate::wrap::RangeKind;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, LazyLock, Weak};

const HELD: u8 = 0;
const READY: u8 = 1;
const QUEUED: u8 = 2;
const REVOKED: u8 = 3;

#[derive(Debug, Default)]
pub(crate) enum SaveDecision {
    #[default]
    Proceed,
    Cancel(Option<String>),
    Hold(SaveHold),
    Redirect {
        path: std::path::PathBuf,
        hold: Option<SaveHold>,
    },
}

#[derive(Debug)]
pub(crate) struct SaveHold(Arc<AtomicU8>);

impl SaveHold {
    pub(super) fn new(buf: DocumentId) -> (Self, SaveRequestId) {
        let ticket = Arc::new(AtomicU8::new(HELD));
        let request = SaveRequestId {
            buf,
            ticket: Arc::downgrade(&ticket),
        };
        (Self(ticket), request)
    }

    pub(super) fn is_held(&self) -> bool {
        self.0.load(Ordering::Relaxed) == HELD
    }

    pub(crate) fn activate(&self) -> bool {
        self.0
            .compare_exchange(HELD, READY, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
    }

    pub(crate) fn expire(&self) -> bool {
        self.0
            .compare_exchange(READY, QUEUED, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
    }

    pub(crate) fn matches_resume(&self, request: &SaveRequestId) -> bool {
        std::ptr::eq(Arc::as_ptr(&self.0), request.ticket.as_ptr())
            && self.0.load(Ordering::Relaxed) == QUEUED
    }
}

#[derive(Debug, Clone)]
pub(crate) struct SaveRequestId {
    pub(crate) buf: DocumentId,
    ticket: Weak<AtomicU8>,
}

impl SaveRequestId {
    pub(super) fn queue_resume(&self) -> bool {
        self.ticket.upgrade().is_some_and(|ticket| {
            ticket
                .compare_exchange(READY, QUEUED, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        })
    }

    pub(super) fn revoke(&self) {
        if let Some(ticket) = self.ticket.upgrade() {
            ticket.store(REVOKED, Ordering::Relaxed);
        }
    }
}

pub(crate) type EventPos = (usize, usize);

#[derive(Debug, Clone)]
pub(crate) struct SelectionView {
    pub(crate) anchor: EventPos,
    pub(crate) head: EventPos,
    pub(crate) kind: RangeKind,
}

fn set_buf(lua: &mlua::Lua, t: &mlua::Table, key: &str, buf: DocumentId) -> mlua::Result<()> {
    t.set(
        key,
        super::lua_host::handles_api::buf_value(lua, buf.get())?,
    )
}

fn set_win(lua: &mlua::Lua, t: &mlua::Table, key: &str, win: u64) -> mlua::Result<()> {
    t.set(key, super::lua_host::windows_api::win_value(lua, win)?)
}

fn set_path(t: &mlua::Table, path: Option<&std::path::Path>) -> mlua::Result<()> {
    if let Some(path) = path {
        t.set("path", path.to_string_lossy().as_ref())?;
    }
    Ok(())
}

fn pos_table(lua: &mlua::Lua, (row, col): EventPos) -> mlua::Result<mlua::Table> {
    let t = lua.create_table()?;
    t.set("row", lua_int(row + 1))?;
    t.set("col", lua_int(col))?;
    Ok(t)
}

const fn range_kind_name(kind: RangeKind) -> &'static str {
    match kind {
        RangeKind::Charwise => "char",
        RangeKind::Linewise => "line",
        RangeKind::Blockwise => "block",
    }
}

#[derive(Debug, Clone)]
pub(crate) enum EventPayload {
    /// A new buffer was opened (or created). Fired after the document is ready.
    BufOpen {
        buf: DocumentId,
        /// Absolute path, if the buffer has one.
        path: Option<std::path::PathBuf>,
        /// Detected filetype, e.g. `"rust"`, `"python"`. `None` if unknown.
        filetype: Option<String>,
        kind: String,
    },

    BufClose {
        id: DocumentId,
        path: Option<std::path::PathBuf>,
        name: String,
        kind: String,
    },

    BufClosePre {
        buf: DocumentId,
        path: Option<std::path::PathBuf>,
        name: String,
        dirty: bool,
    },

    InsertEnter {
        buf: DocumentId,
        mode: &'static str,
    },

    InsertLeave {
        buf: DocumentId,
        mode: &'static str,
    },

    UndoRedo {
        buf: DocumentId,
        direction: &'static str,
        seq: u64,
    },

    /// The focused buffer changed (tab switch, split focus, file open).
    BufEnter {
        buf: DocumentId,
    },

    BufLeave {
        buf: DocumentId,
        next: DocumentId,
    },

    BufSavePre {
        buf: DocumentId,
        path: Option<std::path::PathBuf>,
    },

    BufSavePost {
        buf: DocumentId,
        path: Option<std::path::PathBuf>,
    },

    SearchChanged {
        buf: DocumentId,
        pattern: Option<String>,
        count: usize,
    },
    TextYank {
        buf: DocumentId,
        regname: &'static str,
        kind: RangeKind,
        range: Option<(EventPos, EventPos)>,
        text: Vec<u8>,
    },
    Paste {
        text: Vec<u8>,
    },
    BufRename {
        buf: DocumentId,
        old: Option<String>,
        new: String,
    },
    #[cfg(feature = "treesitter")]
    FileTypeSet {
        buf: DocumentId,
        old: Option<String>,
        new: Option<String>,
    },
    OptionSet {
        buf: Option<DocumentId>,
        win: Option<u64>,
        name: &'static str,
        scope: &'static str,
        old: Option<SettingValue>,
        new: Option<SettingValue>,
    },

    /// A buffer was reloaded from disk (e.g. after an external change).
    BufReload {
        buf: DocumentId,
    },

    /// Coarse change notification for a modified buffer.
    /// Cheap to fire for tools that only need change awareness.
    TextChanged {
        buf: DocumentId,
        changedtick: u64,
        source: Option<Arc<str>>,
        changes: Vec<crate::document::ops::TextChange>,
        truncated: bool,
    },

    BufModifiedSet {
        buf: DocumentId,
        modified: bool,
    },

    CmdlineEnter {
        kind: &'static str,
        text: String,
    },
    CmdlineChanged {
        kind: &'static str,
        text: String,
    },
    CmdlineLeave {
        kind: &'static str,
        text: String,
    },
    CmdlineExecutePre {
        line: String,
    },

    FocusGained,
    FocusLost,

    SelectionChanged {
        buf: DocumentId,
        regions: Vec<SelectionView>,
    },

    #[cfg(feature = "treesitter")]
    SyntaxUpdated {
        buf: DocumentId,
        lang: Option<String>,
    },

    /// The cursor moved. Row and col are 0-indexed.
    CursorMoved {
        buf: DocumentId,
        win: Option<u64>,
        row: usize,
        col: usize,
    },

    /// The cursor has been idle for the configured hold threshold.
    CursorHold {
        buf: DocumentId,
        win: u64,
        row: usize,
        col: usize,
        now: crate::time::Instant,
    },

    /// The editor mode changed.
    ModeChanged {
        from: Mode,
        to: Mode,
    },

    /// Fired once, after all plugins are loaded and the first render is done.
    EditorStart,

    /// Fired just before the editor exits.
    EditorQuit,

    /// The terminal was resized.
    WindowResized {
        rows: u16,
        cols: u16,
    },

    #[cfg(feature = "lsp")]
    /// An LSP server process spawned and connected (before it finishes indexing).
    LspServerConnected {
        language: String,
        server_name: String,
    },

    #[cfg(feature = "lsp")]
    /// An LSP server finished indexing and is ready for requests.
    LspServerReady {
        language: String,
        server_name: String,
    },

    #[cfg(feature = "lsp")]
    /// An LSP server sent a work-done progress tick.
    LspProgress {
        language: String,
        server_name: String,
        token: String,
        title: String,
        message: Option<String>,
        percentage: Option<u32>,
    },

    #[cfg(feature = "lsp")]
    /// LSP diagnostics were received for a file.
    DiagnosticsChanged {
        buf: DocumentId,
        uri: String,
        counts: [usize; 4],
    },

    #[cfg(feature = "lsp")]
    LspAttach {
        buf: DocumentId,
        client: u64,
    },

    #[cfg(feature = "lsp")]
    LspDetach {
        buf: DocumentId,
        client: u64,
    },

    /// A split window gained focus.
    WinEnter {
        win: u64,
        buf: crate::document::DocumentId,
    },

    /// A split window lost focus.
    WinLeave {
        win: u64,
        buf: crate::document::DocumentId,
    },

    WinNew {
        win: u64,
        buf: DocumentId,
    },
    WinClosed {
        win: u64,
        buf: DocumentId,
    },

    /// A window was repositioned via ^WH/J/K/L move.
    WinMoved {
        win: u64,
    },

    /// Two windows had their contents swapped via exchange.
    WinSwapped {
        win1: u64,
        win2: u64,
    },

    #[cfg(feature = "terminal_emulation")]
    TermOpen {
        buf: DocumentId,
    },

    #[cfg(feature = "terminal_emulation")]
    TermOutput {
        buf: DocumentId,
        history: usize,
        total_scrolled: u64,
        epoch: u64,
    },

    #[cfg(feature = "terminal_emulation")]
    TermExit {
        buf: DocumentId,
        code: Option<i32>,
    },
}

impl EventPayload {
    /// Build a Lua table representing this event's payload.
    ///
    /// # Errors
    /// Returns an error if the table cannot be created or a field cannot be set.
    pub(super) fn to_lua_table(&self, lua: &mlua::Lua) -> mlua::Result<mlua::Table> {
        let t = lua.create_table()?;
        self.fill_buffer_fields(lua, &t)?;
        self.fill_edit_fields(lua, &t)?;
        self.fill_text_fields(lua, &t)?;
        self.fill_editor_fields(lua, &t)?;
        self.fill_window_fields(lua, &t)?;
        #[cfg(feature = "terminal_emulation")]
        self.fill_terminal_fields(lua, &t)?;
        #[cfg(feature = "lsp")]
        self.fill_lsp_fields(lua, &t)?;
        Ok(t)
    }

    fn fill_buffer_fields(&self, lua: &mlua::Lua, t: &mlua::Table) -> mlua::Result<()> {
        match self {
            Self::BufOpen {
                buf,
                path,
                filetype,
                kind,
            } => {
                set_buf(lua, t, "buf", *buf)?;
                set_path(t, path.as_deref())?;
                if let Some(ft) = filetype {
                    t.set("filetype", ft.as_str())?;
                }
                t.set("kind", kind.as_str())?;
            }
            Self::BufClose {
                id,
                path,
                name,
                kind,
            } => {
                set_buf(lua, t, "buf", *id)?;
                t.set("id", lua_int(id.get()))?;
                set_path(t, path.as_deref())?;
                t.set("name", name.as_str())?;
                t.set("kind", kind.as_str())?;
            }
            Self::BufClosePre {
                buf,
                path,
                name,
                dirty,
            } => {
                set_buf(lua, t, "buf", *buf)?;
                set_path(t, path.as_deref())?;
                t.set("name", name.as_str())?;
                t.set("dirty", *dirty)?;
            }
            Self::InsertEnter { buf, mode } | Self::InsertLeave { buf, mode } => {
                set_buf(lua, t, "buf", *buf)?;
                t.set("mode", *mode)?;
            }
            Self::UndoRedo {
                buf,
                direction,
                seq,
            } => {
                set_buf(lua, t, "buf", *buf)?;
                t.set("direction", *direction)?;
                t.set("seq", lua_int(*seq))?;
            }
            Self::BufLeave { buf, next } => {
                set_buf(lua, t, "buf", *buf)?;
                set_buf(lua, t, "next", *next)?;
            }
            Self::BufEnter { buf } | Self::BufReload { buf } => set_buf(lua, t, "buf", *buf)?,
            Self::BufSavePre { buf, path } | Self::BufSavePost { buf, path } => {
                set_buf(lua, t, "buf", *buf)?;
                set_path(t, path.as_deref())?;
            }
            Self::BufRename { buf, old, new } => {
                set_buf(lua, t, "buf", *buf)?;
                if let Some(old) = old {
                    t.set("old", old.as_str())?;
                }
                t.set("new", new.as_str())?;
            }
            #[cfg(feature = "treesitter")]
            Self::FileTypeSet { buf, old, new } => {
                set_buf(lua, t, "buf", *buf)?;
                if let Some(old) = old {
                    t.set("old", old.as_str())?;
                }
                if let Some(new) = new {
                    t.set("new", new.as_str())?;
                }
            }
            #[cfg(feature = "treesitter")]
            Self::SyntaxUpdated { buf, lang } => {
                set_buf(lua, t, "buf", *buf)?;
                if let Some(lang) = lang {
                    t.set("lang", lang.as_str())?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn fill_edit_fields(&self, lua: &mlua::Lua, t: &mlua::Table) -> mlua::Result<()> {
        match self {
            Self::SearchChanged {
                buf,
                pattern,
                count,
            } => {
                set_buf(lua, t, "buf", *buf)?;
                if let Some(pattern) = pattern {
                    t.set("pattern", pattern.as_str())?;
                }
                t.set("count", lua_int(*count))?;
            }
            Self::Paste { text } => {
                t.set("text", lua.create_string(text)?)?;
            }
            Self::TextYank {
                buf,
                regname,
                kind,
                range,
                text,
            } => {
                set_buf(lua, t, "buf", *buf)?;
                t.set("regname", *regname)?;
                t.set("kind", range_kind_name(*kind))?;
                if let Some((start, stop)) = range {
                    let range = lua.create_table()?;
                    range.set("start", pos_table(lua, *start)?)?;
                    range.set("stop", pos_table(lua, *stop)?)?;
                    t.set("range", range)?;
                }
                t.set("text", lua.create_string(text)?)?;
            }
            Self::SelectionChanged { buf, regions } => {
                set_buf(lua, t, "buf", *buf)?;
                let list = lua.create_table()?;
                for (index, region) in regions.iter().enumerate() {
                    let entry = lua.create_table()?;
                    entry.set("anchor", pos_table(lua, region.anchor)?)?;
                    entry.set("head", pos_table(lua, region.head)?)?;
                    entry.set("kind", range_kind_name(region.kind))?;
                    list.set(index + 1, entry)?;
                }
                t.set("regions", list)?;
            }
            Self::CursorMoved { buf, win, row, col } => {
                set_buf(lua, t, "buf", *buf)?;
                if let Some(win) = win {
                    set_win(lua, t, "win", *win)?;
                }
                t.set("row", lua_int(*row + 1))?;
                t.set("col", lua_int(*col))?;
            }
            Self::CursorHold {
                buf, win, row, col, ..
            } => {
                set_buf(lua, t, "buf", *buf)?;
                set_win(lua, t, "win", *win)?;
                t.set("row", lua_int(*row + 1))?;
                t.set("col", lua_int(*col))?;
            }
            Self::OptionSet {
                buf,
                win,
                name,
                scope,
                old,
                new,
            } => {
                t.set("name", *name)?;
                t.set("scope", *scope)?;
                if let Some(buf) = buf {
                    set_buf(lua, t, "buf", *buf)?;
                }
                if let Some(win) = win {
                    set_win(lua, t, "win", *win)?;
                }
                if let Some(old) = old {
                    t.set("old", super::lua_host::setting_value_to_lua(lua, old)?)?;
                }
                if let Some(new) = new {
                    t.set("new", super::lua_host::setting_value_to_lua(lua, new)?)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn fill_text_fields(&self, lua: &mlua::Lua, t: &mlua::Table) -> mlua::Result<()> {
        match self {
            Self::TextChanged {
                buf,
                changedtick,
                source,
                changes,
                truncated,
            } => {
                set_buf(lua, t, "buf", *buf)?;
                t.set("changedtick", lua_int(*changedtick))?;
                t.set("source", source.as_deref().unwrap_or("user"))?;
                t.set("truncated", *truncated)?;
                let list = lua.create_table_with_capacity(changes.len(), 0)?;
                for (index, change) in changes.iter().enumerate() {
                    let entry = lua.create_table_with_capacity(0, 5)?;
                    entry.set("start", pos_table(lua, change.start)?)?;
                    entry.set("old_stop", pos_table(lua, change.old_stop)?)?;
                    entry.set("new_stop", pos_table(lua, change.new_stop)?)?;
                    entry.set("old_text", lua.create_string(&change.old_text)?)?;
                    entry.set("new_text", lua.create_string(&change.new_text)?)?;
                    list.set(index + 1, entry)?;
                }
                t.set("changes", list)?;
            }
            Self::BufModifiedSet { buf, modified } => {
                set_buf(lua, t, "buf", *buf)?;
                t.set("modified", *modified)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn fill_editor_fields(&self, _lua: &mlua::Lua, t: &mlua::Table) -> mlua::Result<()> {
        match self {
            Self::CmdlineEnter { kind, text }
            | Self::CmdlineChanged { kind, text }
            | Self::CmdlineLeave { kind, text } => {
                t.set("type", *kind)?;
                t.set("text", text.as_str())?;
            }
            Self::CmdlineExecutePre { line } => t.set("line", line.as_str())?,
            Self::ModeChanged { from, to } => {
                t.set("from", from.as_str())?;
                t.set("to", to.as_str())?;
            }
            Self::WindowResized { rows, cols } => {
                t.set("rows", i64::from(*rows))?;
                t.set("cols", i64::from(*cols))?;
            }
            _ => {}
        }
        Ok(())
    }

    fn fill_window_fields(&self, lua: &mlua::Lua, t: &mlua::Table) -> mlua::Result<()> {
        match self {
            Self::WinEnter { win, buf }
            | Self::WinLeave { win, buf }
            | Self::WinNew { win, buf }
            | Self::WinClosed { win, buf } => {
                set_win(lua, t, "win", *win)?;
                set_buf(lua, t, "buf", *buf)?;
            }
            Self::WinMoved { win } => set_win(lua, t, "win", *win)?,
            Self::WinSwapped { win1, win2 } => {
                set_win(lua, t, "win1", *win1)?;
                set_win(lua, t, "win2", *win2)?;
            }
            _ => {}
        }
        Ok(())
    }

    #[cfg(feature = "terminal_emulation")]
    fn fill_terminal_fields(&self, lua: &mlua::Lua, t: &mlua::Table) -> mlua::Result<()> {
        match self {
            Self::TermOpen { buf } => set_buf(lua, t, "buf", *buf)?,
            Self::TermOutput {
                buf,
                history,
                total_scrolled,
                epoch,
            } => {
                set_buf(lua, t, "buf", *buf)?;
                t.set("history", lua_int(*history))?;
                t.set("total_scrolled", lua_int(*total_scrolled))?;
                t.set("epoch", lua_int(*epoch))?;
            }
            Self::TermExit { buf, code } => {
                set_buf(lua, t, "buf", *buf)?;
                if let Some(code) = code {
                    t.set("code", i64::from(*code))?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    #[cfg(feature = "lsp")]
    fn fill_lsp_fields(&self, lua: &mlua::Lua, t: &mlua::Table) -> mlua::Result<()> {
        match self {
            Self::LspServerConnected {
                language,
                server_name,
            }
            | Self::LspServerReady {
                language,
                server_name,
            } => {
                t.set("language", language.as_str())?;
                t.set("server_name", server_name.as_str())?;
            }
            Self::LspProgress {
                language,
                server_name,
                token,
                title,
                message,
                percentage,
            } => {
                t.set("language", language.as_str())?;
                t.set("server_name", server_name.as_str())?;
                t.set("token", token.as_str())?;
                t.set("title", title.as_str())?;
                if let Some(message) = message {
                    t.set("message", message.as_str())?;
                }
                if let Some(percentage) = percentage {
                    t.set("percentage", i64::from(*percentage))?;
                }
            }
            Self::DiagnosticsChanged { buf, uri, counts } => {
                set_buf(lua, t, "buf", *buf)?;
                t.set("uri", uri.as_str())?;
                let summary = lua.create_table_with_capacity(0, 4)?;
                for (name, count) in ["error", "warn", "info", "hint"].into_iter().zip(counts) {
                    summary.set(name, lua_int(*count))?;
                }
                t.set("counts", summary)?;
            }
            Self::LspAttach { buf, client } | Self::LspDetach { buf, client } => {
                set_buf(lua, t, "buf", *buf)?;
                t.set("client", lua_int(*client))?;
            }
            _ => {}
        }
        Ok(())
    }

    #[must_use]
    pub(crate) const fn is_cancelable(&self) -> bool {
        matches!(
            self,
            Self::BufSavePre { .. }
                | Self::BufClosePre { .. }
                | Self::Paste { .. }
                | Self::CmdlineExecutePre { .. }
        )
    }

    #[must_use]
    pub(crate) const fn name(&self) -> &'static str {
        match self {
            Self::BufOpen { .. } => "BufOpen",
            Self::BufClose { .. } => "BufClose",
            Self::BufClosePre { .. } => "BufClosePre",
            Self::InsertEnter { .. } => "InsertEnter",
            Self::InsertLeave { .. } => "InsertLeave",
            Self::UndoRedo { .. } => "UndoRedo",
            Self::BufEnter { .. } => "BufEnter",
            Self::BufLeave { .. } => "BufLeave",
            Self::BufSavePre { .. } => "BufSavePre",
            Self::BufSavePost { .. } => "BufSavePost",
            Self::BufReload { .. } => "BufReload",
            Self::TextChanged { .. } => "TextChanged",
            Self::BufModifiedSet { .. } => "BufModifiedSet",
            Self::CmdlineEnter { .. } => "CmdlineEnter",
            Self::CmdlineChanged { .. } => "CmdlineChanged",
            Self::CmdlineLeave { .. } => "CmdlineLeave",
            Self::CmdlineExecutePre { .. } => "CmdlineExecutePre",
            Self::FocusGained => "FocusGained",
            Self::FocusLost => "FocusLost",
            Self::SearchChanged { .. } => "SearchChanged",
            Self::TextYank { .. } => "TextYank",
            Self::Paste { .. } => "Paste",
            Self::BufRename { .. } => "BufRename",
            #[cfg(feature = "treesitter")]
            Self::FileTypeSet { .. } => "FileTypeSet",
            Self::OptionSet { .. } => "OptionSet",
            Self::SelectionChanged { .. } => "SelectionChanged",
            #[cfg(feature = "treesitter")]
            Self::SyntaxUpdated { .. } => "SyntaxUpdated",
            Self::CursorMoved { .. } => "CursorMoved",
            Self::CursorHold { .. } => "CursorHold",
            Self::ModeChanged { .. } => "ModeChanged",
            Self::EditorStart => "EditorStart",
            Self::EditorQuit => "EditorQuit",
            Self::WindowResized { .. } => "WindowResized",
            Self::WinEnter { .. } => "WinEnter",
            Self::WinLeave { .. } => "WinLeave",
            Self::WinNew { .. } => "WinNew",
            Self::WinClosed { .. } => "WinClosed",
            Self::WinMoved { .. } => "WinMoved",
            Self::WinSwapped { .. } => "WinSwapped",
            #[cfg(feature = "terminal_emulation")]
            Self::TermOpen { .. } => "TermOpen",
            #[cfg(feature = "terminal_emulation")]
            Self::TermOutput { .. } => "TermOutput",
            #[cfg(feature = "terminal_emulation")]
            Self::TermExit { .. } => "TermExit",
            #[cfg(feature = "lsp")]
            Self::LspServerConnected { .. } => "LspServerConnected",
            #[cfg(feature = "lsp")]
            Self::LspServerReady { .. } => "LspServerReady",
            #[cfg(feature = "lsp")]
            Self::LspProgress { .. } => "LspProgress",
            #[cfg(feature = "lsp")]
            Self::DiagnosticsChanged { .. } => "DiagnosticsChanged",
            #[cfg(feature = "lsp")]
            Self::LspAttach { .. } => "LspAttach",
            #[cfg(feature = "lsp")]
            Self::LspDetach { .. } => "LspDetach",
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct EventSpec {
    pub(super) name: &'static str,
    pub(super) delivery: &'static str,
    pub(super) cancelable: bool,
    pub(super) holdable: bool,
    pub(super) payload: &'static [&'static str],
}

const fn spec(
    name: &'static str,
    delivery: &'static str,
    payload: &'static [&'static str],
) -> EventSpec {
    EventSpec {
        name,
        delivery,
        cancelable: false,
        holdable: false,
        payload,
    }
}

static SPECS: LazyLock<Vec<EventSpec>> = LazyLock::new(build_specs);

fn build_specs() -> Vec<EventSpec> {
    let mut specs = vec![
        spec("BufOpen", "coalesced", &["buf", "path", "filetype", "kind"]),
        EventSpec {
            cancelable: true,
            ..spec("BufClosePre", "sync", &["buf", "path", "name", "dirty"])
        },
        spec("BufClose", "sync", &["buf", "id", "path", "name", "kind"]),
        spec("BufEnter", "sync", &["buf"]),
        spec("BufLeave", "sync", &["buf", "next"]),
        EventSpec {
            cancelable: true,
            holdable: true,
            ..spec("BufSavePre", "sync", &["buf", "path", "set_path"])
        },
        spec("BufSavePost", "sync", &["buf", "path"]),
        spec("BufReload", "sync", &["buf"]),
        spec(
            "TextChanged",
            "coalesced",
            &["buf", "changedtick", "source", "changes", "truncated"],
        ),
        spec("BufModifiedSet", "coalesced", &["buf", "modified"]),
        spec("CmdlineEnter", "sync", &["type", "text"]),
        spec("CmdlineChanged", "sync", &["type", "text"]),
        spec("CmdlineLeave", "sync", &["type", "text"]),
        EventSpec {
            cancelable: true,
            ..spec("CmdlineExecutePre", "sync", &["line"])
        },
        spec("FocusGained", "deferred", &[]),
        spec("FocusLost", "deferred", &[]),
        spec("UndoRedo", "sync", &["buf", "direction", "seq"]),
        spec("InsertEnter", "sync", &["buf", "mode"]),
        spec("InsertLeave", "sync", &["buf", "mode"]),
        spec("SearchChanged", "coalesced", &["buf", "pattern", "count"]),
        spec(
            "TextYank",
            "coalesced",
            &["buf", "regname", "kind", "range", "text"],
        ),
        spec(
            "OptionSet",
            "sync",
            &["name", "scope", "old", "new", "buf", "win"],
        ),
        spec("SelectionChanged", "coalesced", &["buf", "regions"]),
        spec("CursorMoved", "coalesced", &["win", "buf", "row", "col"]),
        spec("CursorHold", "sync", &["buf", "row", "col"]),
        spec("ModeChanged", "sync", &["from", "to"]),
        spec("EditorStart", "sync", &[]),
        spec("EditorQuit", "sync", &[]),
        spec("WindowResized", "coalesced", &["rows", "cols"]),
        spec("WinEnter", "sync", &["win", "buf"]),
        spec("WinLeave", "sync", &["win", "buf"]),
        spec("WinNew", "sync", &["win", "buf"]),
        spec("WinClosed", "sync", &["win", "buf"]),
        spec("WinMoved", "sync", &["win"]),
        spec("WinSwapped", "sync", &["win1", "win2"]),
        spec("PluginLoaded", "deferred", &["name"]),
        spec("PluginUnloaded", "deferred", &["name"]),
        spec("PluginDisabled", "deferred", &["name"]),
        spec("JobExit", "deferred", &["job", "code"]),
        spec("BufRename", "deferred", &["buf", "old", "new"]),
        EventSpec {
            cancelable: true,
            ..spec("Paste", "sync", &["text"])
        },
    ];
    #[cfg(feature = "treesitter")]
    specs.extend([
        spec("SyntaxUpdated", "coalesced", &["buf", "lang"]),
        spec("FileTypeSet", "sync", &["buf", "old", "new"]),
    ]);
    #[cfg(feature = "terminal_emulation")]
    specs.extend([
        spec("TermOpen", "deferred", &["buf"]),
        spec(
            "TermOutput",
            "coalesced",
            &["buf", "history", "total_scrolled", "epoch"],
        ),
        spec("TermExit", "deferred", &["buf", "code"]),
    ]);
    #[cfg(feature = "lsp")]
    specs.extend([
        spec("LspServerConnected", "sync", &["language", "server_name"]),
        spec("LspServerReady", "sync", &["language", "server_name"]),
        spec("LspProgress", "coalesced", &["language", "server_name"]),
        spec("DiagnosticsChanged", "coalesced", &["buf", "uri", "counts"]),
        spec("LspAttach", "deferred", &["buf", "client"]),
        spec("LspDetach", "deferred", &["buf", "client"]),
    ]);
    specs
}

pub(super) fn event_specs() -> &'static [EventSpec] {
    &SPECS
}

pub(super) fn event_spec(name: &str) -> Option<EventSpec> {
    event_specs().iter().find(|spec| spec.name == name).copied()
}
