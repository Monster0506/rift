//! Lua 5.4 plugin host - embeds mlua and exposes the `rift.*` API.

use crate::action::Action;
use crate::document::ops::{BufferChange, BufferTarget, EditPolicy};
use crate::document::DocumentId;
use crate::job_manager::jobs::plugin_process::{JobStream, PluginJobEvent};
use crate::notification::NotificationType;
use crate::plugin::events::{EventPayload, SaveDecision, SaveHold, SaveRequestId};
pub(crate) use crate::plugin::lua_state::{
    AnnotationView, BufAnnotations, BufEntry, BufMeta, BufUpdate, HistoryAvailability,
    LspClientInfo, LspDiagnosticsSnapshot, StateUpdate, SyncKeys, WinEntry,
};
use crate::plugin::lua_value::{lua_index, lua_int, value_into_lua};
use crate::plugin::PluginMutation;
use mlua::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::AtomicU64;
use std::sync::Arc;

static NEXT_JOB_ID: AtomicU64 = AtomicU64::new(1);

/// Parse a `{ fg, bg, bold, italic, underline, strike, reverse }` style subtable.
fn parse_style(st: &LuaTable) -> LuaResult<crate::annotations::presentation::StyleOverride> {
    let color = |key: &str| -> LuaResult<Option<crate::color::Color>> {
        let Some(s) = st.get::<Option<String>>(key)? else {
            return Ok(None);
        };
        crate::color::Color::parse(&s).map(Some).ok_or_else(|| {
            LuaError::RuntimeError(format!(
                "invalid {key} color '{s}': use a color name, \"#rrggbb\", or \"ansiN\""
            ))
        })
    };
    let mut attrs = crate::layer::CellAttrs::default();
    for (key, flag) in crate::layer::CellAttrs::NAMED {
        if st.get(key).unwrap_or(false) {
            attrs = attrs.union(flag);
        }
    }
    Ok(crate::annotations::presentation::StyleOverride {
        fg: color("fg")?,
        bg: color("bg")?,
        attrs,
    })
}

/// Build an optional `Presentation` from an annotation options table's
/// `face` / `style` / `adornment` / `priority` keys (rift.annotations.add).
fn build_presentation(
    opts: &LuaTable,
) -> LuaResult<Option<crate::annotations::presentation::Presentation>> {
    use crate::annotations::presentation::{Adornment, FaceRef, Placement, Presentation};

    let face: Option<String> = opts.get("face")?;
    let style_tbl: Option<LuaTable> = opts.get("style")?;
    let adorn_tbl: Option<LuaTable> = opts.get("adornment")?;
    let priority = opts.get::<Option<i64>>("priority")?.unwrap_or(0);
    let priority =
        i32::try_from(priority.clamp(i64::from(i32::MIN), i64::from(i32::MAX))).unwrap_or_default();

    if face.is_none() && style_tbl.is_none() && adorn_tbl.is_none() && priority == 0 {
        return Ok(None);
    }

    let mut pres = Presentation {
        priority,
        ..Default::default()
    };
    if let Some(f) = face {
        pres.face = Some(FaceRef::new(f));
    }
    if let Some(st) = style_tbl {
        pres.style = Some(parse_style(&st)?);
    }
    if let Some(ad) = adorn_tbl {
        let text: String = ad.get::<Option<String>>("text")?.unwrap_or_default();
        let placement = match ad.get::<Option<String>>("placement")?.as_deref() {
            Some("leading") => Placement::Leading,
            Some("overlay") => Placement::Overlay,
            Some("conceal") => Placement::Conceal,
            _ => Placement::Trailing,
        };
        let mut adornment = Adornment::new(text, placement);
        if let Some(af) = ad.get::<Option<String>>("face")? {
            adornment = adornment.with_face(FaceRef::new(af));
        }
        if let Some(ast) = ad.get::<Option<LuaTable>>("style")? {
            adornment = adornment.with_style(parse_style(&ast)?);
        }
        pres.adornment = Some(adornment);
    }
    Ok(Some(pres))
}

fn setting_value_to_lua(
    lua: &Lua,
    value: &crate::command_line::settings::descriptor::SettingValue,
) -> LuaResult<LuaValue> {
    use crate::command_line::settings::descriptor::SettingValue;
    Ok(match value {
        SettingValue::Bool(b) => LuaValue::Boolean(*b),
        SettingValue::Integer(n) => LuaValue::Integer(lua_int(*n)),
        SettingValue::Float(f) => LuaValue::Number(*f),
        SettingValue::Enum(_)
        | SettingValue::Color(_)
        | SettingValue::Path(_)
        | SettingValue::Text(_) => LuaValue::String(lua.create_string(value.to_display_string())?),
    })
}

#[cfg(feature = "lsp")]
fn lua_to_json(v: LuaValue) -> Result<serde_json::Value, String> {
    match v {
        LuaValue::Nil => Ok(serde_json::Value::Null),
        LuaValue::Boolean(b) => Ok(serde_json::Value::Bool(b)),
        LuaValue::Integer(n) => Ok(serde_json::Value::Number(n.into())),
        LuaValue::Number(f) => serde_json::Number::from_f64(f)
            .map(serde_json::Value::Number)
            .ok_or_else(|| format!("non-finite float {f}")),
        LuaValue::String(s) => Ok(serde_json::Value::String(s.to_string_lossy())),
        LuaValue::Table(t) => {
            let len = t.raw_len();
            if len > 0 {
                let arr: Result<Vec<_>, _> = (1..=len)
                    .map(|i| lua_to_json(t.raw_get::<LuaValue>(i).map_err(|e| e.to_string())?))
                    .collect();
                Ok(serde_json::Value::Array(arr?))
            } else {
                let mut map = serde_json::Map::new();
                for pair in t.pairs::<LuaValue, LuaValue>() {
                    let (k, val) = pair.map_err(|e| e.to_string())?;
                    let key = match k {
                        LuaValue::String(s) => s.to_string_lossy().clone(),
                        LuaValue::Integer(n) => n.to_string(),
                        _ => continue,
                    };
                    map.insert(key, lua_to_json(val)?);
                }
                Ok(serde_json::Value::Object(map))
            }
        }
        _ => Err("unsupported Lua type".to_string()),
    }
}

fn line_bytes(buffer: &crate::buffer::TextBuffer, row: usize) -> Vec<u8> {
    let mut bytes = buffer.get_line_bytes(row);
    while bytes.last() == Some(&b'\r') {
        bytes.pop();
    }
    bytes
}

const fn anchor_view(anchor: &crate::plugin::AnnotationAnchorSpec) -> (&'static str, usize, usize) {
    use crate::plugin::AnnotationAnchorSpec;
    match *anchor {
        AnnotationAnchorSpec::Line(l) => ("line", l, l),
        AnnotationAnchorSpec::Point(p) => ("point", p, p),
        AnnotationAnchorSpec::Range(s, e) => ("range", s, e),
    }
}

/// Build the Lua table a query function hands back for one annotation.
fn annotation_view_to_table(lua: &Lua, v: &AnnotationView) -> LuaResult<LuaTable> {
    let t = lua.create_table()?;
    t.set("id", v.id)?;
    t.set("kind", v.kind.as_ref())?;
    t.set("owner", v.owner)?;
    t.set("anchor", v.anchor)?;
    t.set("start", lua_int(v.start))?;
    t.set("end", lua_int(v.end))?;
    t.set("visible", v.visible)?;
    t.set("interactive", v.interactive)?;
    if let Ok(p) = value_into_lua(v.payload.clone(), lua) {
        t.set("payload", p)?;
    }
    Ok(t)
}

#[derive(Default)]
struct MutationLog {
    origin: Option<crate::plugin::PluginGeneration>,
    items: Vec<(Option<crate::plugin::PluginGeneration>, PluginMutation)>,
}

impl MutationLog {
    fn push(&mut self, mutation: PluginMutation) {
        self.items.push((self.origin, mutation));
    }

    fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    fn take(&mut self) -> Vec<(Option<crate::plugin::PluginGeneration>, PluginMutation)> {
        std::mem::take(&mut self.items)
    }
}

pub(super) fn plugin_identity(path: &std::path::Path) -> String {
    path.file_stem().map_or_else(
        || path.to_string_lossy().into_owned(),
        |stem| stem.to_string_lossy().into_owned(),
    )
}

pub(super) fn plugin_files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut entries: Vec<std::path::PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "lua"))
        .collect();
    entries.sort();
    entries
}

/// State shared between Lua API closures and the host.
/// Stored behind `Rc<RefCell>` so closures can be `'static`.
struct LuaSharedState {
    /// Mutations queued by Lua plugin calls; drained by `PluginHost`.
    mutations: MutationLog,
    plugin_origins: std::collections::HashMap<String, crate::plugin::PluginGeneration>,
    bufs: std::collections::HashMap<u64, BufSnapshot>,
    creation_ids: Vec<u64>,
    creation_failures: std::collections::HashMap<u64, String>,
    /// Active buffer ID.
    buf_id: usize,
    mode: String,
    /// Snapshot of all open buffers with rich metadata.
    buf_list: Vec<BufEntry>,
    /// Counter used to assign unique slot IDs when `rift.on()` is called.
    next_slot: u32,
    /// Current terminal dimensions (rows, cols).
    window_size: (u16, u16),
    /// Current scroll position (`top_line`, `left_col`).
    scroll: (usize, usize),
    /// Snapshot of all split windows with layout info, updated before each dispatch.
    win_list: Vec<WinEntry>,
    /// ID of the currently focused window.
    focused_win_id: u64,
    /// ID of the previously focused window, if any.
    previous_win_id: Option<u64>,
    win_ids: Vec<u64>,
    written: std::collections::HashSet<u64>,
    win_failures: std::collections::HashMap<u64, String>,
    env_overrides: std::collections::HashMap<String, Option<String>>,
    float_open: Option<u64>,
    float_title: Option<String>,
    next_float_id: u64,
    /// Snapshot of LSP diagnostics: `normalized_uri` -> [(line, col, severity, message)].
    /// severity: 1=error, 2=warning, 3=info, 4=hint
    lsp_diagnostics: LspDiagnosticsSnapshot,
    lsp_clients: Vec<LspClientInfo>,
    current_plugin: Option<String>,
    plugin_health: std::collections::HashMap<String, PluginHealth>,
    is_active: bool,
    save_holds: std::collections::HashMap<DocumentId, (Option<String>, SaveRequestId)>,
    buffer_vars: std::collections::HashMap<
        u64,
        std::collections::HashMap<String, crate::annotations::value::Value>,
    >,
    user_settings: crate::state::UserSettings,
    synced: SyncKeys,
    diverged: std::collections::HashSet<u64>,
    closing: std::collections::HashSet<u64>,
    timers: timer_api::Timers,
    plugin_options: plugin_options_api::PluginOptions,
    search_pattern: Option<String>,
    #[cfg(feature = "treesitter")]
    language_loader: Arc<crate::syntax::loader::LanguageLoader>,
    #[cfg(feature = "treesitter")]
    syntax: std::collections::HashMap<u64, crate::syntax::snapshot::BufferSyntax>,
    #[cfg(feature = "treesitter")]
    query_cache: std::collections::HashMap<
        (String, crate::syntax::loader::QueryKind),
        (String, Rc<tree_sitter::Query>),
    >,
}

struct BufSnapshot {
    buffer: crate::buffer::TextBuffer,
    meta: BufMeta,
    options: crate::document::definitions::DocumentOptions,
    annotations: Vec<AnnotationView>,
    selection: Vec<crate::selection::Region>,
    next_annotation_id: u64,
}

impl Default for BufSnapshot {
    fn default() -> Self {
        Self {
            buffer: crate::buffer::TextBuffer::default(),
            meta: BufMeta::default(),
            options: crate::document::definitions::DocumentOptions::default(),
            annotations: Vec::new(),
            selection: Vec::new(),
            next_annotation_id: 1,
        }
    }
}

impl BufSnapshot {
    fn apply(&mut self, update: BufUpdate) {
        if let Some(buffer) = update.text {
            self.buffer = buffer;
        }
        if let Some(meta) = update.meta {
            let (row, col) = meta.cursor;
            let _ = BufferChange::Cursor { row, col }
                .apply(BufferTarget::Snapshot(&mut self.buffer, meta.edit_policy));
            self.meta = meta;
        }
        if let Some(options) = update.options {
            self.options = options;
        }
        if let Some(annotations) = update.annotations {
            self.annotations = annotations.views;
            self.next_annotation_id = annotations.next_id;
        }
        if let Some(selection) = update.selection {
            self.selection = selection;
        }
    }
}

#[derive(Default)]
struct PluginHealth {
    budget_failures: u32,
    disabled: bool,
    last_budget_error: Option<String>,
}

fn opts_buf(opts: Option<&LuaTable>) -> LuaResult<Option<u64>> {
    let Some(opts) = opts else {
        return Ok(None);
    };
    Ok(opts.get::<Option<handles_api::BufArg>>("buf")?.map(|b| b.0))
}

fn buf_or_current(shared: &RefCell<LuaSharedState>, buf: Option<u64>) -> LuaResult<u64> {
    shared.borrow().target(buf)
}

fn opts_target(shared: &RefCell<LuaSharedState>, opts: Option<&LuaTable>) -> LuaResult<u64> {
    buf_or_current(shared, opts_buf(opts)?)
}

fn parse_action(api: &str, action: &str) -> LuaResult<Action> {
    action
        .parse::<Action>()
        .map_err(|e| LuaError::RuntimeError(format!("{api}: {}", e.message)))
}

fn same_file(a: &str, b: &str) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

impl LuaSharedState {
    const fn current_id(&self) -> u64 {
        self.buf_id as u64
    }

    fn target(&self, buf: Option<u64>) -> LuaResult<u64> {
        match buf {
            None => Ok(self.current_id()),
            Some(id) if self.snapshot(id).is_some() => Ok(id),
            Some(id) => Err(self.missing(id, format!("no open buffer {id}"))),
        }
    }

    fn switch_buffer(&mut self, id: u64) -> LuaResult<()> {
        let id = self.target(Some(id))?;
        self.buf_id = usize::try_from(id).map_err(LuaError::external)?;
        for entry in &mut self.buf_list {
            entry.is_current = entry.id as u64 == id;
        }
        self.synced.buf_list = None;
        self.mutations
            .push(PluginMutation::SwitchToBuffer(DocumentId::new(id)));
        Ok(())
    }

    pub(super) fn missing(&self, buf: u64, fallback: String) -> LuaError {
        let message = self
            .creation_failures
            .get(&buf)
            .map_or(fallback, |reason| format!("creation failed: {reason}"));
        LuaError::RuntimeError(message)
    }

    fn snapshot(&self, buf: u64) -> Option<&BufSnapshot> {
        if self.closing.contains(&buf) {
            return None;
        }
        self.bufs.get(&buf)
    }

    pub(super) fn find_open_path(&self, path: &str) -> Option<u64> {
        self.buf_list.iter().find_map(|entry| {
            let id = entry.id as u64;
            let entry_path = entry.path.as_deref()?;
            let same = entry_path == path || same_file(entry_path, path);
            (same && self.snapshot(id).is_some()).then_some(id)
        })
    }

    fn annotations(&self, buf: u64) -> &[AnnotationView] {
        self.snapshot(buf).map_or(&[], |snap| &snap.annotations)
    }

    fn queue_buffer_change(&mut self, mutation: PluginMutation) {
        if let Some((id, operation, change)) = mutation.buffer_change() {
            let buf = id.get();
            if operation == "text edit" {
                self.written.insert(buf);
            }
            if let Some(snap) = self.bufs.get_mut(&buf) {
                let buffer = &mut snap.buffer;
                let revision = buffer.revision();
                let cursor = buffer.cursor();
                let _ = change.apply(BufferTarget::Snapshot(buffer, snap.meta.edit_policy));
                let text_changed = buffer.revision() != revision;
                if text_changed {
                    snap.meta.is_dirty = true;
                    snap.meta.history = HistoryAvailability {
                        can_undo: true,
                        can_redo: false,
                    };
                }
                if text_changed || buffer.cursor() != cursor {
                    let pos = buffer.cursor();
                    let row = buffer.line_index.get_line_at(pos);
                    snap.meta.cursor = (row, pos - buffer.line_index.get_line_start(row));
                    self.diverged.insert(buf);
                }
            }
        }
        self.mutations.push(mutation);
    }

    fn queue_selection(&mut self, buf: u64, regions: Vec<crate::selection::Region>) {
        if let Some(snap) = self.bufs.get_mut(&buf) {
            snap.selection.clone_from(&regions);
        }
        self.mutations.push(PluginMutation::SetSelection {
            buf: DocumentId::new(buf),
            regions,
        });
    }

    fn edit_local_snapshot(&mut self, buf: u64, edit: impl FnOnce(&mut BufSnapshot)) {
        let Some(snap) = self.bufs.get_mut(&buf) else {
            return;
        };
        edit(snap);
        self.diverged.insert(buf);
    }

    pub(super) fn reserve_local_buf(
        &mut self,
        kind: &str,
        title: Option<&str>,
        lines: &[String],
        read_only: bool,
        path: Option<&str>,
    ) -> LuaResult<u64> {
        if !self.is_active {
            return Err(LuaError::RuntimeError(
                "cannot create buffer: plugin generation is retired".into(),
            ));
        }
        let id = self.creation_ids.pop().ok_or_else(|| {
            LuaError::RuntimeError("creation quota exceeded; continue from rift.schedule".into())
        })?;
        let buffer = crate::buffer::TextBuffer::from_text(&lines.join("\n"));
        self.buf_list.push(BufEntry {
            id: usize::try_from(id).map_err(LuaError::external)?,
            name: title.unwrap_or(kind).to_string(),
            is_dirty: false,
            is_current: false,
            kind: kind.to_string(),
            path: path.map(str::to_string),
            line_count: buffer.get_total_lines(),
            is_read_only: read_only,
        });
        self.bufs.insert(
            id,
            BufSnapshot {
                buffer,
                meta: BufMeta {
                    kind: kind.to_string(),
                    edit_policy: EditPolicy::for_new_buffer(read_only),
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        self.diverged.insert(id);
        self.synced.buf_list = None;
        Ok(id)
    }

    fn create_local_buf(
        &mut self,
        kind: &str,
        title: Option<&str>,
        lines: &[String],
        read_only: bool,
    ) -> LuaResult<u64> {
        let id = self.reserve_local_buf(kind, title, lines, read_only, None)?;
        self.buf_id = usize::try_from(id).map_err(LuaError::external)?;
        for entry in &mut self.buf_list {
            entry.is_current = entry.id as u64 == id;
        }
        Ok(id)
    }

    fn plugin_disabled(&self, plugin: Option<&str>) -> bool {
        plugin
            .and_then(|plugin| self.plugin_health.get(plugin))
            .is_some_and(|health| health.disabled)
    }

    fn new(language_loader: Arc<crate::syntax::loader::LanguageLoader>) -> Self {
        #[cfg(not(feature = "treesitter"))]
        drop(language_loader);
        Self {
            mutations: MutationLog::default(),
            plugin_origins: std::collections::HashMap::new(),
            bufs: std::collections::HashMap::new(),
            creation_ids: Vec::new(),
            creation_failures: std::collections::HashMap::new(),
            buf_id: 0,
            mode: "normal".to_string(),
            buf_list: Vec::new(),
            next_slot: 1,
            window_size: (0, 0),
            scroll: (0, 0),
            win_list: Vec::new(),
            focused_win_id: 0,
            previous_win_id: None,
            win_ids: Vec::new(),
            written: std::collections::HashSet::new(),
            win_failures: std::collections::HashMap::new(),
            env_overrides: std::collections::HashMap::new(),
            float_open: None,
            float_title: None,
            next_float_id: 0,
            lsp_diagnostics: std::collections::HashMap::new(),
            lsp_clients: Vec::new(),
            current_plugin: None,
            plugin_health: std::collections::HashMap::new(),
            is_active: true,
            save_holds: std::collections::HashMap::new(),
            buffer_vars: std::collections::HashMap::new(),
            user_settings: crate::state::UserSettings::new(),
            synced: SyncKeys::default(),
            diverged: std::collections::HashSet::new(),
            closing: std::collections::HashSet::new(),
            timers: timer_api::Timers::default(),
            plugin_options: plugin_options_api::PluginOptions::default(),
            search_pattern: None,
            #[cfg(feature = "treesitter")]
            language_loader,
            #[cfg(feature = "treesitter")]
            syntax: std::collections::HashMap::new(),
            #[cfg(feature = "treesitter")]
            query_cache: std::collections::HashMap::new(),
        }
    }
}

fn registered_commands(lua: &Lua) -> Vec<(String, String, Option<String>)> {
    let Ok(cmds) = lua.globals().get::<LuaTable>("_rift_commands") else {
        return Vec::new();
    };
    cmds.pairs::<String, LuaTable>()
        .flatten()
        .map(|(name, entry)| {
            let desc: String = entry.get("description").unwrap_or_default();
            let arg_type: Option<String> = entry.get("arg_type").ok().flatten();
            (name, desc, arg_type)
        })
        .collect()
}

/// Owns the Lua VM and registers the `rift.*` API.
pub(super) struct LuaHost {
    lua: Lua,
    shared: Rc<RefCell<LuaSharedState>>,
    /// Absolute deadline for the in-flight Lua call, checked by a VM
    /// instruction hook so a runaway handler aborts instead of freezing.
    hook_deadline: Rc<RefCell<Option<std::time::Instant>>>,
    generation: crate::plugin::PluginGeneration,
}

const PRELUDE: &str = r#"
-- rift.log level constants
rift.log = { DEBUG = "debug", INFO = "info", WARN = "warn", ERROR = "error" }

function rift.get_current_line(opts)
    local row = select(1, rift.get_cursor(opts))
    local lines = rift.get_lines(row, row, opts)
    return lines[1] or ""
end

function rift.set_current_line(text, opts)
    local row = select(1, rift.get_cursor(opts))
    rift.replace_lines(row, row, {text}, opts)
end

function rift.delete_current_line(opts)
    local row = select(1, rift.get_cursor(opts))
    rift.replace_lines(row, row, {}, opts)
end

-- rift.inspect(val) -> string  (pretty-prints any Lua value)
function rift.inspect(val, _depth)
    local depth = _depth or 0
    local t = type(val)
    if t == "table" then
        if depth > 4 then return "{...}" end
        local parts = {}
        for k, v in pairs(val) do
            local ks = type(k) == "string" and k or ("[" .. tostring(k) .. "]")
            table.insert(parts, ks .. " = " .. rift.inspect(v, depth + 1))
        end
        return "{" .. table.concat(parts, ", ") .. "}"
    elseif t == "string" then
        return string.format("%q", val)
    else
        return tostring(val)
    end
end

-- rift.json - minimal JSON encode/decode
rift.json = {}
function rift.json.encode(val)
    local t = type(val)
    if t == "nil" then return "null"
    elseif t == "boolean" then return val and "true" or "false"
    elseif t == "number" then return tostring(val)
    elseif t == "string" then
        return '"' .. val:gsub('\\', '\\\\'):gsub('"', '\\"'):gsub('\n', '\\n'):gsub('\t', '\\t') .. '"'
    elseif t == "table" then
        local n = #val
        if n > 0 then
            local parts = {}
            for i = 1, n do parts[i] = rift.json.encode(val[i]) end
            return "[" .. table.concat(parts, ",") .. "]"
        else
            local parts = {}
            for k, v in pairs(val) do
                if type(k) == "string" then
                    table.insert(parts, rift.json.encode(k) .. ":" .. rift.json.encode(v))
                end
            end
            return "{" .. table.concat(parts, ",") .. "}"
        end
    end
    return "null"
end

-- rift.json.decode(str) -> value
-- Minimal recursive descent JSON parser (no unicode escapes, no numbers in exponent form).
do
    local MAX_JSON_DEPTH = 200

    local function skip_ws(s, i)
        while i <= #s and s:sub(i,i):match("%s") do i = i + 1 end
        return i
    end
    local parse_value  -- forward declaration

    local function parse_string(s, i)
        -- i points at opening quote
        i = i + 1
        local out = {}
        while i <= #s do
            local c = s:sub(i,i)
            if c == '"' then return table.concat(out), i + 1 end
            if c == '\\' then
                i = i + 1
                local e = s:sub(i,i)
                if     e == '"'  then out[#out+1] = '"'
                elseif e == '\\' then out[#out+1] = '\\'
                elseif e == '/'  then out[#out+1] = '/'
                elseif e == 'n'  then out[#out+1] = '\n'
                elseif e == 't'  then out[#out+1] = '\t'
                elseif e == 'r'  then out[#out+1] = '\r'
                else out[#out+1] = e end
            else
                out[#out+1] = c
            end
            i = i + 1
        end
        error("unterminated string")
    end

    local function parse_array(s, i, depth)
        i = i + 1  -- skip '['
        local arr = {}
        i = skip_ws(s, i)
        if s:sub(i,i) == ']' then return arr, i + 1 end
        while true do
            local v; v, i = parse_value(s, i, depth)
            arr[#arr+1] = v
            i = skip_ws(s, i)
            local c = s:sub(i,i)
            if c == ']' then return arr, i + 1 end
            if c ~= ',' then error("expected ',' or ']'") end
            i = i + 1
        end
    end

    local function parse_object(s, i, depth)
        i = i + 1  -- skip '{'
        local obj = {}
        i = skip_ws(s, i)
        if s:sub(i,i) == '}' then return obj, i + 1 end
        while true do
            i = skip_ws(s, i)
            if s:sub(i,i) ~= '"' then error("expected string key") end
            local k; k, i = parse_string(s, i)
            i = skip_ws(s, i)
            if s:sub(i,i) ~= ':' then error("expected ':'") end
            i = i + 1
            local v; v, i = parse_value(s, i, depth)
            obj[k] = v
            i = skip_ws(s, i)
            local c = s:sub(i,i)
            if c == '}' then return obj, i + 1 end
            if c ~= ',' then error("expected ',' or '}'") end
            i = i + 1
        end
    end

    parse_value = function(s, i, depth)
        depth = depth + 1
        if depth > MAX_JSON_DEPTH then error("json too deeply nested") end
        i = skip_ws(s, i)
        local c = s:sub(i,i)
        if c == '"' then return parse_string(s, i)
        elseif c == '[' then return parse_array(s, i, depth)
        elseif c == '{' then return parse_object(s, i, depth)
        elseif s:sub(i, i+3) == "true"  then return true,  i + 4
        elseif s:sub(i, i+4) == "false" then return false, i + 5
        elseif s:sub(i, i+3) == "null"  then return nil,   i + 4
        else
            -- number
            local num_str = s:match("^-?%d+%.?%d*", i)
            if num_str then return tonumber(num_str), i + #num_str end
            error("unexpected character: " .. c)
        end
    end

    function rift.json.decode(str)
        local ok, val = pcall(function() return (parse_value(str, 1, 0)) end)
        if ok then return val end
        return nil, val  -- nil, error_message
    end
end

-- Returns the word (alphanumeric + underscore) under the cursor, or "" if none.
function rift.get_word_at_cursor(opts)
    local row, col = rift.get_cursor(opts)
    local line = rift.get_lines(row, row, opts)[1] or ""
    -- col is 0-indexed byte offset; Lua strings are 1-indexed
    local pos = col + 1
    if pos > #line then pos = #line end
    if pos < 1 or not line:sub(pos, pos):match("[%w_]") then return "" end
    -- Walk left to start of word
    local s = pos
    while s > 1 and line:sub(s - 1, s - 1):match("[%w_]") do s = s - 1 end
    -- Walk right to end of word
    local e = pos
    while e < #line and line:sub(e + 1, e + 1):match("[%w_]") do e = e + 1 end
    return line:sub(s, e)
end

function rift.debounce(fn, ms)
    local id
    return function(...)
        local args = table.pack(...)
        if id then rift.timer_stop(id) end
        id = rift.timer(ms, function()
            id = nil
            fn(table.unpack(args, 1, args.n))
        end)
    end
end

function rift.throttle(fn, ms)
    local waiting, pending
    local function open_window()
        waiting = rift.timer(ms, function()
            waiting = nil
            if pending then
                local args = pending
                pending = nil
                open_window()
                fn(table.unpack(args, 1, args.n))
            end
        end)
    end
    return function(...)
        if waiting then
            pending = table.pack(...)
            return
        end
        open_window()
        fn(...)
    end
end

function rift.schedule(fn)
    rift.defer(fn)
end

-- rift.plugins - plugin ownership and lifecycle management
rift.plugins = {}
rift.plugins.enable = _rift_enable_plugin

-- rift.plugins.list() -> string[]
function rift.plugins.list()
    local seen = {}
    for _, name in pairs(_rift_slot_plugin) do seen[name] = true end
    for _, registry in ipairs({
        _rift_commands, _rift_actions, _rift_action_handlers,
        _rift_enter_handlers, _rift_leave_handlers, _rift_buffer_kinds,
        _rift_annotation_kinds, _rift_annotation_bindings, _rift_jobs
    }) do
        for _, entry in pairs(registry) do
            if entry.plugin then seen[entry.plugin] = true end
        end
    end
    for name in pairs(_rift_plugin_keymaps) do seen[name] = true end
    for name in pairs(_rift_plugin_timers()) do seen[name] = true end
    for name in pairs(_rift_highlight_namespaces) do seen[name] = true end
    for name in pairs(_rift_load_errors) do seen[name] = true end
    local result = {}
    for name in pairs(seen) do result[#result+1] = name end
    table.sort(result)
    return result
end

function rift.plugins.info(name)
    local handlers = {}
    if _rift_plugin_slots[name] then
        for _, slot_id in ipairs(_rift_plugin_slots[name]) do
            local event = _rift_slot_events[slot_id]
            if event then handlers[#handlers+1] = {slot=slot_id, event=event} end
        end
    end
    local commands = {}
    for cmd_name, entry in pairs(_rift_commands) do
        if entry.plugin == name then commands[#commands+1] = cmd_name end
    end
    local actions = {}
    for action_id, entry in pairs(_rift_actions) do
        if type(entry) == "table" and entry.plugin == name then
            actions[#actions+1] = action_id
        end
    end
    local keys = {}
    if _rift_plugin_keymaps[name] then
        for _, k in ipairs(_rift_plugin_keymaps[name]) do
            keys[#keys+1] = {mode=k.mode, keys=k.keys}
        end
    end
    local jobs = 0
    for _, entry in pairs(_rift_jobs) do
        if entry.plugin == name then jobs = jobs + 1 end
    end
    local status, error = _rift_plugin_status(name)
    return {
        handlers=handlers, commands=commands, actions=actions, keys=keys,
        jobs=jobs, timers=_rift_plugin_timers()[name] or 0, status=status, error=error,
    }
end

-- rift.plugins.unload(name)
function rift.plugins.unload(name)
    if _rift_plugin_slots[name] then
        for _, slot_id in ipairs(_rift_plugin_slots[name]) do
            rift.off(slot_id)
        end
        _rift_plugin_slots[name] = nil
    end
    local to_remove = {}
    for cmd_name, entry in pairs(_rift_commands) do
        if entry.plugin == name then to_remove[#to_remove+1] = cmd_name end
    end
    for _, cmd_name in ipairs(to_remove) do _rift_commands[cmd_name] = nil end
    to_remove = {}
    for action_id, entry in pairs(_rift_actions) do
        if type(entry) == "table" and entry.plugin == name then
            to_remove[#to_remove+1] = action_id
        end
    end
    for _, action_id in ipairs(to_remove) do _rift_actions[action_id] = nil end
    if _rift_plugin_keymaps[name] then
        for _, k in ipairs(_rift_plugin_keymaps[name]) do
            rift.unmap(k.mode, k.keys)
        end
        _rift_plugin_keymaps[name] = nil
    end
    for _, registry in ipairs({
        _rift_action_handlers, _rift_enter_handlers, _rift_leave_handlers,
        _rift_buffer_kinds, _rift_annotation_kinds, _rift_annotation_bindings
    }) do
        local keys = {}
        for key, entry in pairs(registry) do
            if entry.plugin == name then keys[#keys+1] = key end
        end
        for _, key in ipairs(keys) do registry[key] = nil end
    end
    _rift_unload_owned(name)
    _rift_load_errors[name] = nil
end

function rift.job.run(cmd, opts, cb)
    if type(opts) == "function" then
        cb, opts = opts, nil
    end
    if type(cb) ~= "function" then
        error("rift.job.run: a callback is required", 2)
    end
    local spec = {}
    for key, value in pairs(opts or {}) do spec[key] = value end
    local out, err = {}, {}
    spec.on_stdout = function(lines)
        for _, line in ipairs(lines) do out[#out + 1] = line end
    end
    spec.on_stderr = function(lines)
        for _, line in ipairs(lines) do err[#err + 1] = line end
    end
    spec.on_exit = function(code)
        local result = {
            code = code,
            stdout = table.concat(out, "\n"),
            stderr = table.concat(err, "\n"),
        }
        if code == -1 then
            cb("job failed to run", result)
        else
            cb(nil, result)
        end
    end
    if type(cmd) == "table" then
        spec.cmd = cmd[1]
        spec.args = { table.unpack(cmd, 2) }
        return rift.job.spawn(spec)
    end
    return rift.job.exec(cmd, spec)
end
"#;

impl LuaHost {
    #[cfg(test)]
    /// Create a new Lua VM with a fresh generation and register the full `rift` API table.
    ///
    /// # Errors
    /// Returns an error if the Lua VM or the `rift` API table cannot be set up.
    fn new() -> LuaResult<Self> {
        let plugin_id = crate::plugin::PluginId::allocate();
        let gen = crate::plugin::PluginGeneration::allocate(plugin_id);
        Self::with_generation(
            gen,
            Arc::new(crate::syntax::loader::LanguageLoader::new(
                std::path::PathBuf::new(),
            )),
        )
    }

    /// Create a new Lua VM bound to a specific plugin generation.
    ///
    /// # Errors
    /// Returns an error if the Lua VM or the `rift` API table cannot be set up.
    pub(super) fn with_generation(
        generation: crate::plugin::PluginGeneration,
        language_loader: Arc<crate::syntax::loader::LanguageLoader>,
    ) -> LuaResult<Self> {
        let lua = Lua::new_with(
            LuaStdLib::COROUTINE
                | LuaStdLib::TABLE
                | LuaStdLib::IO
                | LuaStdLib::OS
                | LuaStdLib::STRING
                | LuaStdLib::UTF8
                | LuaStdLib::MATH
                | LuaStdLib::PACKAGE,
            LuaOptions::default(),
        )?;
        let shared = Rc::new(RefCell::new(LuaSharedState::new(language_loader)));
        lua.set_app_data(Rc::clone(&shared));
        let hook_deadline: Rc<RefCell<Option<std::time::Instant>>> = Rc::new(RefCell::new(None));
        {
            let deadline = Rc::clone(&hook_deadline);
            // Checked every 100k VM instructions - cheap enough to run continuously,
            // frequent enough to abort a runaway handler well under a second.
            let _ = lua.set_hook(
                mlua::HookTriggers::new().every_nth_instruction(100_000),
                move |_lua, _debug| {
                    let past_deadline = deadline
                        .borrow_mut()
                        .is_some_and(|dl| std::time::Instant::now() >= dl);
                    if past_deadline {
                        return Err(mlua::Error::RuntimeError(
                            "plugin handler exceeded its time budget and was cancelled".into(),
                        ));
                    }
                    Ok(mlua::VmState::Continue)
                },
            );
        }

        {
            let os_table: LuaTable = lua.globals().get("os")?;
            let err_fn = lua.create_function(|_, _: LuaMultiValue| -> LuaResult<()> {
                Err(LuaError::RuntimeError(
                    "os.execute() is disabled; use rift.job.start(opts) or rift.job.shell(cmd, opts) instead"
                        .to_string(),
                ))
            })?;
            os_table.set("execute", err_fn)?;
        }
        Self::remove_unsafe_stdlib(&lua)?;

        // Internal handler/registration tables: _rift_handlers[event] = {{slot,fn}},
        // _rift_slot_{events,plugin}[slot] and _rift_plugin_{slots,keymaps}[plugin] index them for rift.off/unload.
        lua.globals().set("_rift_handlers", lua.create_table()?)?;
        lua.globals()
            .set("_rift_slot_events", lua.create_table()?)?;
        lua.globals()
            .set("_rift_slot_plugin", lua.create_table()?)?;
        lua.globals()
            .set("_rift_plugin_slots", lua.create_table()?)?;
        lua.globals()
            .set("_rift_plugin_keymaps", lua.create_table()?)?;
        // _rift_action_handlers["<kind>\0<verb>"] = fn(ctx)  (annotation actions)
        lua.globals()
            .set("_rift_action_handlers", lua.create_table()?)?;
        // _rift_enter_handlers[kind] / _rift_leave_handlers[kind] = fn(ctx),
        // when the cursor enters/leaves an annotation of that kind.
        lua.globals()
            .set("_rift_enter_handlers", lua.create_table()?)?;
        lua.globals()
            .set("_rift_leave_handlers", lua.create_table()?)?;
        lua.globals()
            .set("_rift_buffer_kinds", lua.create_table()?)?;

        let api = lua.create_table()?;

        Self::register_lifecycle(&lua, &shared)?;
        Self::register_handlers(&lua, &api, &shared)?;
        Self::register_float(&lua, &api, &shared)?;
        Self::register_annotations(&lua, &api, &shared)?;
        Self::register_cursor_lines(&lua, &api, &shared)?;
        Self::register_commands(&lua, &api, &shared)?;
        Self::register_emit(&lua, &api, &shared)?;
        Self::register_jobs(&lua, &api, &shared)?;
        Self::register_edits(&lua, &api, &shared)?;
        Self::register_line_edits(&lua, &api, &shared)?;
        Self::register_options(&lua, &api, &shared)?;
        Self::register_buffer_info(&lua, &api, &shared)?;
        Self::register_buffer_ops(&lua, &api, &shared)?;
        Self::register_editor_state(&lua, &api, &shared)?;
        Self::register_action_list(&lua, &api)?;
        Self::register_scroll(&lua, &api, &shared)?;
        Self::register_search(&lua, &api, &shared)?;
        Self::register_keymaps(&lua, &api, &shared)?;
        Self::register_windows(&lua, &api, &shared)?;
        windows_api::register(&lua, &api, &shared)?;
        options_api::register(&lua, &api, &shared)?;
        events_api::register(&lua, &api, &shared)?;
        actions_api::register(&lua, &api, &shared)?;
        Self::register_filetypes(&lua, &api, &shared)?;
        #[cfg(feature = "lsp")]
        Self::register_lsp(&lua, &api, &shared)?;
        #[cfg(not(feature = "lsp"))]
        Self::register_lsp_stub(&lua, &api)?;
        Self::register_package_path(&lua, &api)?;
        Self::register_buffer_kind(&lua, &api, &shared)?;
        Self::register_buffer_create(&lua, &api, &shared)?;
        Self::register_buffer_vars(&lua, &api, &shared)?;
        highlight_api::register(&lua, &api, &shared)?;
        treesitter_api::register(&lua, &api, &shared)?;
        Self::register_services(&lua, &api, &shared)?;
        Self::finish(lua, api, shared, hook_deadline, generation)
    }

    fn register_services(
        lua: &Lua,
        api: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        files_api::register(lua, api, shared)?;
        let ui = lua.create_table()?;
        floats_api::register(lua, &ui, shared)?;
        api.set("ui", ui)?;
        timer_api::register(lua, api, shared)?;
        search_api::register(lua, api, shared)?;
        ui_api::register(lua, api, shared)
    }

    fn add_handler(
        lua: &Lua,
        shared: &RefCell<LuaSharedState>,
        event_name: String,
        callback: LuaFunction,
        configure: impl FnOnce(&LuaTable) -> LuaResult<()>,
    ) -> LuaResult<i64> {
        let (slot_id, plugin_name) = {
            let mut s = shared.borrow_mut();
            let id = s.next_slot;
            s.next_slot += 1;
            (id, s.current_plugin.clone())
        };
        let handlers: LuaTable = lua.globals().get("_rift_handlers")?;
        let list: Option<LuaTable> = handlers.get(event_name.as_str())?;
        let list = if let Some(t) = list {
            t
        } else {
            let t = lua.create_table()?;
            handlers.set(event_name.as_str(), t.clone())?;
            t
        };
        let entry = lua.create_table()?;
        entry.set("slot", slot_id)?;
        entry.set("fn", callback)?;
        if let Some(name) = &plugin_name {
            entry.set("plugin", name.as_str())?;
        }
        configure(&entry)?;
        list.push(entry)?;
        let slot_events: LuaTable = lua.globals().get("_rift_slot_events")?;
        slot_events.set(i64::from(slot_id), event_name)?;
        if let Some(name) = &plugin_name {
            let slot_plugin: LuaTable = lua.globals().get("_rift_slot_plugin")?;
            slot_plugin.set(i64::from(slot_id), name.as_str())?;
            let plugin_slots: LuaTable = lua.globals().get("_rift_plugin_slots")?;
            let slots_list: Option<LuaTable> = plugin_slots.get(name.as_str())?;
            let slots_list = if let Some(t) = slots_list {
                t
            } else {
                let t = lua.create_table()?;
                plugin_slots.set(name.as_str(), t.clone())?;
                t
            };
            slots_list.push(i64::from(slot_id))?;
        }
        Ok(i64::from(slot_id))
    }

    fn remove_slot(lua: &Lua, handle: i64) -> LuaResult<()> {
        let slot_events: LuaTable = lua.globals().get("_rift_slot_events")?;
        let event_name: Option<String> = slot_events.get(handle)?;
        let Some(event_name) = event_name else {
            return Ok(());
        };
        let handlers: LuaTable = lua.globals().get("_rift_handlers")?;
        let list: Option<LuaTable> = handlers.get(event_name.as_str())?;
        if let Some(list) = list {
            let new_list = lua.create_table()?;
            for entry in list.sequence_values::<LuaTable>() {
                let entry = entry?;
                let slot: i64 = entry.get("slot").unwrap_or(0);
                if slot != handle {
                    new_list.push(entry)?;
                }
            }
            handlers.set(event_name.as_str(), new_list)?;
        }
        slot_events.set(handle, LuaValue::Nil)?;
        let slot_plugin: LuaTable = lua.globals().get("_rift_slot_plugin")?;
        slot_plugin.set(handle, LuaNil)?;
        Ok(())
    }

    fn register_handlers(
        lua: &Lua,
        api: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        // rift.on(event_name, handler_fn) -> handle (integer)
        // Returns a handle that can be passed to rift.off() to unregister.
        {
            let sh = Rc::clone(shared);
            let on_fn =
                lua.create_function(move |lua, (event_name, callback): (String, LuaFunction)| {
                    Self::add_handler(lua, &sh, event_name, callback, |_| Ok(()))
                })?;
            api.set("on", on_fn)?;
        }

        // rift.off(handle) - unregister a handler by its slot handle
        {
            let f = lua.create_function(|lua, handle: i64| Self::remove_slot(lua, handle))?;
            api.set("off", f)?;
        }

        // rift.notify(level, message)
        // level: "info" | "warn" | "error" | "success"
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, (level, message): (String, String)| {
                let level = match level.as_str() {
                    "warn" | "warning" => NotificationType::Warning,
                    "error" => NotificationType::Error,
                    "success" => NotificationType::Success,
                    _ => NotificationType::Info,
                };
                sh.borrow_mut()
                    .mutations
                    .push(PluginMutation::Notify { message, level });
                Ok(())
            })?;
            api.set("notify", f)?;
        }

        Ok(())
    }

    fn register_lifecycle(lua: &Lua, shared: &Rc<RefCell<LuaSharedState>>) -> LuaResult<()> {
        for name in [
            "_rift_highlight_namespaces",
            "_rift_annotation_kinds",
            "_rift_annotation_bindings",
            "_rift_load_errors",
            "_rift_jobs",
        ] {
            lua.globals().set(name, lua.create_table()?)?;
        }
        let sh = Rc::clone(shared);
        lua.globals().set(
            "_rift_unload_owned",
            lua.create_function(move |lua, owner: String| {
                let namespaces: LuaTable = lua.globals().get("_rift_highlight_namespaces")?;
                if let Some(owned) = namespaces.get::<Option<LuaTable>>(owner.as_str())? {
                    for ns in owned.pairs::<String, bool>() {
                        let (ns, _) = ns?;
                        sh.borrow_mut()
                            .mutations
                            .push(PluginMutation::ClearNsHighlights {
                                buf: None,
                                ns,
                                owner: Some(owner.clone()),
                            });
                    }
                    namespaces.set(owner.as_str(), LuaNil)?;
                }
                Self::stop_plugin_jobs(lua, &sh, &owner)?;
                plugin_options_api::remove_owner(&sh, &owner);
                #[cfg(feature = "lsp")]
                Self::drop_plugin_lsp(lua, &sh, &owner)?;
                let mut s = sh.borrow_mut();
                s.plugin_health.remove(&owner);
                s.timers.remove_owned(&owner);
                s.save_holds.retain(|_, (plugin, request)| {
                    if plugin.as_deref() == Some(owner.as_str()) {
                        request.revoke();
                        false
                    } else {
                        true
                    }
                });
                s.mutations.push(PluginMutation::UnloadPlugin { owner });
                Ok(())
            })?,
        )?;
        let sh = Rc::clone(shared);
        lua.globals().set(
            "_rift_enable_plugin",
            lua.create_function(move |_, name: String| {
                if let Some(health) = sh.borrow_mut().plugin_health.get_mut(&name) {
                    health.disabled = false;
                    health.budget_failures = 0;
                }
                Ok(())
            })?,
        )?;
        let sh = Rc::clone(shared);
        lua.globals().set(
            "_rift_plugin_status",
            lua.create_function(move |lua, name: String| {
                let load_errors: LuaTable = lua.globals().get("_rift_load_errors")?;
                if let Some(error) = load_errors.get::<Option<String>>(name.as_str())? {
                    return Ok(("failed", Some(error)));
                }
                let s = sh.borrow();
                let health = s.plugin_health.get(&name);
                let status = if health.is_some_and(|h| h.disabled) {
                    "disabled"
                } else {
                    "active"
                };
                Ok((status, health.and_then(|h| h.last_budget_error.clone())))
            })?,
        )?;
        Ok(())
    }

    fn remove_unsafe_stdlib(lua: &Lua) -> LuaResult<()> {
        let globals = lua.globals();
        let io: LuaTable = globals.get("io")?;
        io.set("popen", LuaNil)?;
        let os: LuaTable = globals.get("os")?;
        for name in ["exit", "remove", "rename", "tmpname"] {
            os.set(name, LuaNil)?;
        }
        let package: LuaTable = globals.get("package")?;
        package.set("loadlib", LuaNil)?;
        package.set("cpath", LuaNil)?;
        let searchers: LuaTable = package.get("searchers")?;
        for index in (3..=searchers.raw_len()).rev() {
            searchers.raw_set(index, LuaNil)?;
        }
        Ok(())
    }

    fn register_package_path(lua: &Lua, api: &LuaTable) -> LuaResult<()> {
        {
            let f = lua.create_function(|lua, path: String| {
                let path = path.replace('\\', "/");
                let package: LuaTable = lua.globals().get("package")?;
                let current: String = package.get("path")?;
                package.set("path", format!("{current};{path}/?.lua"))
            })?;
            api.set("add_package_path", f)?;
        }

        Ok(())
    }

    fn finish(
        lua: Lua,
        api: LuaTable,
        shared: Rc<RefCell<LuaSharedState>>,
        hook_deadline: Rc<RefCell<Option<std::time::Instant>>>,
        generation: crate::plugin::PluginGeneration,
    ) -> LuaResult<Self> {
        lua.globals().set("rift", api.clone())?;

        // Embedded Lua prelude - convenience wrappers that don't need Rust bindings.
        lua.load(PRELUDE).set_name("rift:prelude").exec()?;

        let guard = lua.create_table()?;
        guard.set("__index", api.clone())?;
        guard.set(
            "__newindex",
            lua.create_function(|_, (_, key, _): (mlua::Value, mlua::Value, mlua::Value)| {
                let name = match &key {
                    mlua::Value::String(s) => s.to_string_lossy(),
                    other => other.type_name().to_owned(),
                };
                Err::<(), _>(mlua::Error::RuntimeError(format!(
                    "rift is frozen: cannot set rift.{name}"
                )))
            })?,
        )?;
        let proxy = lua.create_table()?;
        proxy.set_metatable(Some(guard))?;
        lua.globals().set("rift", proxy)?;

        Ok(Self {
            lua,
            shared,
            hook_deadline,
            generation,
        })
    }

    /// The owning plugin generation for this Lua VM.
    #[must_use]
    pub(super) const fn generation(&self) -> crate::plugin::PluginGeneration {
        self.generation
    }

    /// Mark this Lua host as retiring, rejecting new mutations.
    pub(super) fn mark_retiring(&self) {
        let mut s = self.shared.borrow_mut();
        s.is_active = false;
        for (_, (_, request)) in s.save_holds.drain() {
            request.revoke();
        }
    }

    pub(super) fn synced_keys(&self) -> SyncKeys {
        self.shared.borrow().synced
    }

    pub(super) fn take_creation_ids(&self) -> Vec<u64> {
        std::mem::take(&mut self.shared.borrow_mut().creation_ids)
    }

    pub(super) fn take_window_ids(&self) -> Vec<u64> {
        std::mem::take(&mut self.shared.borrow_mut().win_ids)
    }

    pub(super) fn note_window_failure(&self, id: u64, reason: String) {
        let mut guard = self.shared.borrow_mut();
        let s = &mut *guard;
        s.win_list.retain(|win| win.id != id);
        s.win_failures.insert(id, reason);
        s.synced.win_list = None;
    }

    pub(super) fn note_creation_failure(&self, id: u64, reason: String) {
        let mut guard = self.shared.borrow_mut();
        let s = &mut *guard;
        s.bufs.remove(&id);
        s.buf_list.retain(|entry| entry.id as u64 != id);
        s.buffer_vars.remove(&id);
        s.diverged.remove(&id);
        s.creation_failures.insert(id, reason);
        s.synced.buf_list = None;
    }

    pub(super) fn for_each_diverged_buffer(&self, mut visit: impl FnMut(u64)) {
        for &id in &self.shared.borrow().diverged {
            visit(id);
        }
    }

    pub(super) fn reconcile_buffers(&self, mut current: impl FnMut(u64) -> Option<BufUpdate>) {
        let mut shared = self.shared.borrow_mut();
        let LuaSharedState { diverged, bufs, .. } = &mut *shared;
        for id in diverged.drain() {
            if let Some(update) = current(id) {
                bufs.entry(id).or_default().apply(update);
            } else {
                bufs.remove(&id);
            }
        }
    }

    /// Update the buffer snapshot that `rift.get_lines()` and friends read.
    /// Call this before dispatching an event.
    pub(super) fn update_state(&self, update: StateUpdate<'_>) {
        fn replace<T>(slot: &mut T, synced: &mut Option<u64>, value: Option<T>, key: Option<u64>) {
            if let Some(value) = value {
                *slot = value;
                *synced = key;
            }
        }

        let mut guard = self.shared.borrow_mut();
        let s = &mut *guard;
        s.buf_id = update.buf_id;
        s.creation_ids = update.creation_ids;
        s.closing.clear();
        if let Some(bufs) = update.bufs {
            s.bufs
                .retain(|id, _| bufs.iter().any(|(live, _)| live == id));
            for (id, fresh) in bufs {
                s.bufs.entry(id).or_default().apply(fresh);
            }
        }
        s.mode = update.mode.to_string();
        s.window_size = update.window_size;
        s.search_pattern = update.search_pattern;
        s.scroll = update.scroll;
        s.focused_win_id = update.focused_win_id;
        s.previous_win_id = update.previous_win_id;
        s.win_ids = update.win_ids;
        s.written.clear();
        let keys = update.keys;
        let synced = &mut s.synced;
        replace(
            &mut s.buf_list,
            &mut synced.buf_list,
            update.buf_list,
            keys.buf_list,
        );
        replace(
            &mut s.win_list,
            &mut synced.win_list,
            update.win_list,
            keys.win_list,
        );
        replace(
            &mut s.lsp_diagnostics,
            &mut synced.lsp_diagnostics,
            update.lsp_diagnostics,
            keys.lsp_diagnostics,
        );
        replace(
            &mut s.lsp_clients,
            &mut synced.lsp_clients,
            update.lsp_clients,
            keys.lsp_clients,
        );
        replace(
            &mut s.buffer_vars,
            &mut synced.buffer_vars,
            update.buffer_vars,
            keys.buffer_vars,
        );
        replace(
            &mut s.user_settings,
            &mut synced.user_settings,
            update.user_settings,
            keys.user_settings,
        );
        #[cfg(feature = "treesitter")]
        if let Some(syntax) = update.syntax {
            let mut synced = std::mem::take(&mut s.syntax);
            s.syntax = syntax
                .into_iter()
                .filter_map(|(doc, fresh)| Some((doc, fresh.or_else(|| synced.remove(&doc))?)))
                .collect();
        }
    }

    /// Budget for one automatic (non-user-initiated) Lua call - event
    /// handlers, not explicit commands/actions the user just triggered.
    const AUTO_DISPATCH_BUDGET: std::time::Duration = std::time::Duration::from_millis(150);

    const USER_CALL_BUDGET: std::time::Duration = std::time::Duration::from_secs(2);

    /// Runs `f` with `hook_deadline` set so the VM hook can abort it past
    /// budget. Saves/restores the prior deadline for reentrant dispatch.
    fn call_budgeted<T>(
        &self,
        budget: std::time::Duration,
        f: impl FnOnce() -> LuaResult<T>,
    ) -> LuaResult<T> {
        let deadline = std::time::Instant::now() + budget;
        let prev = self.hook_deadline.borrow_mut().replace(deadline);
        let result = f();
        *self.hook_deadline.borrow_mut() = prev;
        result
    }

    fn call_plugin<T>(
        &self,
        plugin: Option<&str>,
        budget: std::time::Duration,
        f: impl FnOnce() -> LuaResult<T>,
    ) -> LuaResult<T> {
        let started = std::time::Instant::now();
        let result = self.with_current_plugin(plugin, || self.call_budgeted(budget, f));
        if let Some(plugin) = plugin {
            self.record_budget_outcome(plugin, &result, started.elapsed() >= budget);
        }
        result
    }

    fn with_current_plugin<T>(&self, plugin: Option<&str>, f: impl FnOnce() -> T) -> T {
        let (previous_plugin, previous_origin) = {
            let mut shared = self.shared.borrow_mut();
            let origin = plugin.and_then(|name| shared.plugin_origins.get(name).copied());
            let previous_origin = std::mem::replace(&mut shared.mutations.origin, origin);
            let previous_plugin =
                std::mem::replace(&mut shared.current_plugin, plugin.map(str::to_owned));
            (previous_plugin, previous_origin)
        };
        let result = f();
        let mut shared = self.shared.borrow_mut();
        shared.current_plugin = previous_plugin;
        shared.mutations.origin = previous_origin;
        result
    }

    const BUDGET_FAILURE_LIMIT: u32 = 3;

    fn record_budget_outcome<T>(&self, plugin: &str, result: &LuaResult<T>, over_budget: bool) {
        let disabled = {
            let mut guard = self.shared.borrow_mut();
            let s = &mut *guard;
            match result {
                Ok(_) => {
                    if let Some(health) = s.plugin_health.get_mut(plugin) {
                        health.budget_failures = 0;
                    }
                    false
                }
                Err(error) if over_budget => {
                    let health = s.plugin_health.entry(plugin.to_owned()).or_default();
                    health.budget_failures += 1;
                    health.last_budget_error = Some(error.to_string());
                    let disable =
                        health.budget_failures >= Self::BUDGET_FAILURE_LIMIT && !health.disabled;
                    if disable {
                        health.disabled = true;
                        s.mutations.push(PluginMutation::Notify {
                            message: format!(
                                "plugin {plugin} was disabled after {} consecutive time-budget overruns; run rift.plugins.enable({plugin:?}) to turn it back on",
                                Self::BUDGET_FAILURE_LIMIT
                            ),
                            level: NotificationType::Warning,
                        });
                    }
                    disable
                }
                Err(_) => false,
            }
        };
        if disabled {
            let _ = Self::stop_plugin_jobs(&self.lua, &self.shared, plugin);
        }
    }

    fn is_disabled(&self, plugin: Option<&str>) -> bool {
        self.shared.borrow().plugin_disabled(plugin)
    }

    fn callback_entry(
        lua: &Lua,
        shared: &RefCell<LuaSharedState>,
        callback: LuaFunction,
    ) -> LuaResult<LuaTable> {
        let entry = lua.create_table()?;
        entry.set("fn", callback)?;
        if let Some(plugin) = shared.borrow().current_plugin.as_deref() {
            entry.set("plugin", plugin)?;
        }
        Ok(entry)
    }

    fn entry_plugin(entry: &LuaTable) -> Option<String> {
        entry.get::<Option<String>>("plugin").ok().flatten()
    }

    fn plugin_error(plugin: Option<&str>, origin: &str, error: &dyn std::fmt::Display) -> String {
        let stem = plugin
            .and_then(|p| std::path::Path::new(p).file_stem())
            .and_then(std::ffi::OsStr::to_str)
            .unwrap_or("lua");
        format!("[{stem}:{origin}] {error}")
    }

    fn report_error(&self, plugin: Option<&str>, origin: &str, error: &dyn std::fmt::Display) {
        self.shared
            .borrow_mut()
            .mutations
            .push(PluginMutation::Notify {
                message: Self::plugin_error(plugin, origin, error),
                level: NotificationType::Error,
            });
    }

    /// Dispatch an `EventPayload` to all registered Lua handlers.
    /// Returns error strings for any handlers that raised a Lua error.
    #[must_use]
    pub(super) fn dispatch_event(&self, event: &EventPayload) -> Vec<String> {
        match event {
            EventPayload::BufClose { buf } => self.revoke_save_hold(*buf),
            EventPayload::EditorQuit => {
                for (_, (_, request)) in self.shared.borrow_mut().save_holds.drain() {
                    request.revoke();
                }
            }
            _ => {}
        }
        self.dispatch_event_impl(event, None)
    }

    pub(super) fn dispatch_save_pre(
        &self,
        event: &EventPayload,
        buf: DocumentId,
    ) -> (Vec<String>, SaveDecision) {
        self.revoke_save_hold(buf);
        let mut decision = SaveDecision::Proceed;
        let errors = self.dispatch_event_impl(event, Some((buf, &mut decision)));
        (errors, decision)
    }

    fn revoke_save_hold(&self, buf: DocumentId) {
        if let Some((_, request)) = self.shared.borrow_mut().save_holds.remove(&buf) {
            request.revoke();
        }
    }

    fn dispatch_event_impl(
        &self,
        event: &EventPayload,
        mut save_pre: Option<(DocumentId, &mut SaveDecision)>,
    ) -> Vec<String> {
        let handlers: LuaTable = match self.lua.globals().get("_rift_handlers") {
            Ok(t) => t,
            Err(_) => return vec![],
        };
        let list: Option<LuaTable> = match handlers.get(event.name()) {
            Ok(v) => v,
            Err(_) => return vec![],
        };
        let Some(list) = list else {
            return vec![];
        };
        let ev_table = if save_pre.is_none() {
            match event.to_lua_table(&self.lua) {
                Ok(t) => Some(t),
                Err(e) => {
                    return vec![format!(
                        "failed to build event table for {}: {}",
                        event.name(),
                        e
                    )];
                }
            }
        } else {
            None
        };

        let filter_payload = match &ev_table {
            Some(table) => table.clone(),
            None => match event.to_lua_table(&self.lua) {
                Ok(table) => table,
                Err(e) => {
                    return vec![format!(
                        "failed to build event table for {}: {}",
                        event.name(),
                        e
                    )];
                }
            },
        };
        let snapshot = events_api::ordered_entries(&self.lua, &self.shared, &list, &filter_payload);
        let mut errors = Vec::new();
        for entry in snapshot {
            match entry {
                Ok(entry) => {
                    let plugin = Self::entry_plugin(&entry);
                    if self.is_disabled(plugin.as_deref()) {
                        continue;
                    }
                    let f: LuaFunction = match entry.get("fn") {
                        Ok(f) => f,
                        Err(e) => {
                            errors.push(Self::plugin_error(
                                plugin.as_deref(),
                                event.name(),
                                &format_args!("bad handler entry: {e}"),
                            ));
                            continue;
                        }
                    };
                    let call_result = if let Some((buf, decision)) = save_pre.as_mut() {
                        entry.get("slot").and_then(|slot| {
                            self.call_save_pre_handler(
                                event,
                                *buf,
                                slot,
                                plugin.as_deref(),
                                &f,
                                decision,
                            )
                            .map(|requested| {
                                if !matches!(requested, SaveDecision::Proceed) {
                                    **decision = requested;
                                }
                            })
                        })
                    } else {
                        self.call_plugin(plugin.as_deref(), Self::AUTO_DISPATCH_BUDGET, || {
                            f.call::<()>(ev_table.clone())
                        })
                    };
                    events_api::take_once(&self.lua, &entry);
                    if let Err(e) = call_result {
                        errors.push(Self::plugin_error(plugin.as_deref(), event.name(), &e));
                    }
                }
                Err(e) => errors.push(Self::plugin_error(
                    None,
                    event.name(),
                    &format_args!("bad handler: {e}"),
                )),
            }
        }
        errors
    }

    fn call_save_pre_handler(
        &self,
        event: &EventPayload,
        buf: DocumentId,
        slot: i64,
        plugin: Option<&str>,
        f: &LuaFunction,
        prior: &SaveDecision,
    ) -> LuaResult<SaveDecision> {
        let can_hold = match prior {
            SaveDecision::Proceed => true,
            SaveDecision::Hold(hold) => !hold.is_held(),
            SaveDecision::Cancel(_) => false,
        };
        let ev = event.to_lua_table(&self.lua)?;
        ev.set("cancelled", matches!(prior, SaveDecision::Cancel(_)))?;
        let decision = Rc::new(RefCell::new(Some(SaveDecision::Proceed)));
        let cancel = Rc::clone(&decision);
        let cancelled_ev = ev.clone();
        ev.set(
            "cancel",
            self.lua.create_function(move |_, reason: Option<String>| {
                let mut cancel = cancel.borrow_mut();
                if matches!(*cancel, None | Some(SaveDecision::Cancel(_))) {
                    return Ok(false);
                }
                *cancel = Some(SaveDecision::Cancel(reason));
                cancelled_ev.set("cancelled", true)?;
                Ok(true)
            })?,
        )?;
        let hold = Rc::clone(&decision);
        let shared = Rc::clone(&self.shared);
        let owner = plugin.map(str::to_owned);
        ev.set(
            "hold",
            self.lua.create_function(move |lua, ()| {
                let mut decision = hold.borrow_mut();
                if !can_hold || !matches!(*decision, Some(SaveDecision::Proceed)) {
                    return Ok(None);
                }
                let slots: LuaTable = lua.globals().get("_rift_slot_events")?;
                if !slots.contains_key(slot)? {
                    return Ok(None);
                }
                let (hold, request) = SaveHold::new(buf);
                let continuation = request.clone();
                let shared_resume = Rc::clone(&shared);
                let resume = lua.create_function(move |_, ()| {
                    if !continuation.queue_resume() {
                        return Ok(false);
                    }
                    shared_resume
                        .borrow_mut()
                        .mutations
                        .push(PluginMutation::ResumeSave {
                            request: continuation.clone(),
                        });
                    Ok(true)
                })?;
                shared
                    .borrow_mut()
                    .save_holds
                    .insert(buf, (owner.clone(), request));
                *decision = Some(SaveDecision::Hold(hold));
                Ok(Some(resume))
            })?,
        )?;

        let result = self.call_plugin(plugin, Self::AUTO_DISPATCH_BUDGET, || f.call::<()>(ev));
        let requested = decision.borrow_mut().take().unwrap_or_default();
        result.map(|()| requested)
    }

    /// Invoke the Lua handler registered for an annotation (kind, verb) with a
    fn invoke_buffer_callback(
        &self,
        buf_id: u64,
        kind: &str,
        field: &str,
        action: Option<&str>,
    ) -> bool {
        {
            let s = self.shared.borrow_mut();
            if !s.is_active {
                return false;
            }
        }
        let kinds: LuaTable = match self.lua.globals().get("_rift_buffer_kinds") {
            Ok(table) => table,
            Err(_) => return false,
        };
        let entry: LuaTable = match kinds.get::<Option<LuaTable>>(kind) {
            Ok(Some(entry)) => entry,
            _ => return false,
        };
        let plugin = Self::entry_plugin(&entry);
        if self.is_disabled(plugin.as_deref()) {
            return false;
        }
        let Ok(opts) = entry.get::<LuaTable>("opts") else {
            return false;
        };
        let callback: LuaFunction = match opts.get::<Option<LuaFunction>>(field) {
            Ok(Some(callback)) => callback,
            _ => return false,
        };
        let Ok(context) = self.lua.create_table() else {
            return false;
        };
        if context.set("buffer", buf_id).is_err() || context.set("kind", kind).is_err() {
            return false;
        }
        if let Some(action) = action {
            if context.set("action", action).is_err() {
                return false;
            }
        }

        if let Err(error) = self.call_plugin(plugin.as_deref(), Self::AUTO_DISPATCH_BUDGET, || {
            callback.call::<()>(context)
        }) {
            self.report_error(plugin.as_deref(), &format!("{kind}.{field}"), &error);
        }
        true
    }

    #[must_use]
    pub(super) fn invoke_buffer_action(&self, buf_id: u64, kind: &str, action: &str) -> bool {
        self.invoke_buffer_callback(buf_id, kind, "on_action", Some(action))
    }

    #[must_use]
    pub(super) fn invoke_buffer_save(&self, buf_id: u64, kind: &str) -> bool {
        self.invoke_buffer_callback(buf_id, kind, "on_save", None)
    }

    #[must_use]
    pub(super) fn invoke_buffer_close(&self, buf_id: u64, kind: &str) -> bool {
        self.invoke_buffer_callback(buf_id, kind, "on_close", None)
    }

    pub(super) fn deliver_job_event(&self, job: u64, event: PluginJobEvent) {
        let Ok(jobs) = self.lua.globals().get::<LuaTable>("_rift_jobs") else {
            return;
        };
        let Ok(Some(entry)) = jobs.get::<Option<LuaTable>>(job) else {
            return;
        };
        if event.is_final() {
            let _ = jobs.set(job, LuaNil);
        }
        let plugin = Self::entry_plugin(&entry);
        if self.is_disabled(plugin.as_deref()) {
            return;
        }
        let (field, arg) = match event {
            PluginJobEvent::Output(stream, lines) => {
                let field = match stream {
                    JobStream::Stdout => "on_stdout",
                    JobStream::Stderr => "on_stderr",
                };
                let Ok(lines) = self.lua.create_sequence_from(lines) else {
                    return;
                };
                (field, LuaValue::Table(lines))
            }
            PluginJobEvent::Exit(code) => ("on_exit", LuaValue::Integer(i64::from(code))),
            PluginJobEvent::Failed(error) => {
                self.report_error(plugin.as_deref(), "job", &error);
                ("on_exit", LuaValue::Integer(-1))
            }
        };
        let Ok(Some(callback)) = entry.get::<Option<LuaFunction>>(field) else {
            return;
        };
        if let Err(error) = self.call_plugin(plugin.as_deref(), Self::AUTO_DISPATCH_BUDGET, || {
            callback.call::<()>(arg)
        }) {
            self.report_error(plugin.as_deref(), &format!("job.{field}"), &error);
        }
    }

    /// context table. Returns `true` if a handler was found and called.
    #[must_use]
    pub(super) fn invoke_annotation_action(
        &self,
        ctx: &crate::plugin::AnnotationActionCtx,
    ) -> bool {
        let handlers: LuaTable = match self.lua.globals().get("_rift_action_handlers") {
            Ok(t) => t,
            Err(_) => return false,
        };
        let key = format!("{}\u{0}{}", ctx.kind, ctx.verb);
        let entry: LuaTable = match handlers.get::<Option<LuaTable>>(key.as_str()) {
            Ok(Some(entry)) => entry,
            _ => return false,
        };
        let plugin = Self::entry_plugin(&entry);
        if self.is_disabled(plugin.as_deref()) {
            return false;
        }
        let Ok(f) = entry.get::<LuaFunction>("fn") else {
            return false;
        };
        let Ok(t) = self.lua.create_table() else {
            return false;
        };
        let _ = t.set("annotation_id", ctx.annotation_id);
        let _ = t.set("kind", ctx.kind.as_str());
        let _ = t.set("verb", ctx.verb.as_str());
        let _ = t.set("position", lua_int(ctx.position));
        let _ = t.set("buffer", lua_int(ctx.buffer));
        if let Ok(p) = value_into_lua(ctx.payload.clone(), &self.lua) {
            let _ = t.set("payload", p);
        }
        if let Ok(p) = value_into_lua(ctx.params.clone(), &self.lua) {
            let _ = t.set("params", p);
        }
        if let Err(error) = self.call_plugin(plugin.as_deref(), Self::USER_CALL_BUDGET, || {
            f.call::<()>(t)
        }) {
            self.report_error(
                plugin.as_deref(),
                &format!("{}.{}", ctx.kind, ctx.verb),
                &error,
            );
        }
        true
    }

    /// Invoke the Lua cursor enter/leave hook for an annotation kind, if registered.
    /// `enter` selects the handler table; true if a handler ran.
    #[must_use]
    pub(super) fn invoke_annotation_hook(
        &self,
        enter: bool,
        ctx: &crate::plugin::AnnotationHoverCtx,
    ) -> bool {
        let (table_name, hook) = if enter {
            ("_rift_enter_handlers", "on_enter")
        } else {
            ("_rift_leave_handlers", "on_leave")
        };
        let handlers: LuaTable = match self.lua.globals().get(table_name) {
            Ok(t) => t,
            Err(_) => return false,
        };
        let entry: LuaTable = match handlers.get::<Option<LuaTable>>(ctx.kind.as_str()) {
            Ok(Some(entry)) => entry,
            _ => return false,
        };
        let plugin = Self::entry_plugin(&entry);
        if self.is_disabled(plugin.as_deref()) {
            return false;
        }
        let Ok(f) = entry.get::<LuaFunction>("fn") else {
            return false;
        };
        let Ok(t) = self.lua.create_table() else {
            return false;
        };
        let _ = t.set("annotation_id", ctx.annotation_id);
        let _ = t.set("kind", ctx.kind.as_str());
        let _ = t.set("position", lua_int(ctx.position));
        let _ = t.set("buffer", lua_int(ctx.buffer));
        if let Ok(p) = value_into_lua(ctx.payload.clone(), &self.lua) {
            let _ = t.set("payload", p);
        }
        if let Err(error) = self.call_plugin(plugin.as_deref(), Self::AUTO_DISPATCH_BUDGET, || {
            f.call::<()>(t)
        }) {
            self.report_error(plugin.as_deref(), &format!("{}.{hook}", ctx.kind), &error);
        }
        true
    }

    fn action_context(&self) -> LuaResult<LuaTable> {
        let ctx = self.lua.create_table()?;
        ctx.set("args", self.lua.create_table()?)?;
        let shared = self.shared.borrow();
        ctx.set("mode", shared.mode.as_str())?;
        if let Ok(id) = u64::try_from(shared.buf_id) {
            ctx.set("buf", handles_api::buf_value(&self.lua, id)?)?;
        }
        Ok(ctx)
    }

    /// Execute a plugin command registered via `rift.register_command`.
    /// Returns `true` if a handler was found and called.
    #[must_use]
    pub(super) fn execute_command(&self, name: &str, args: &[String]) -> bool {
        let cmds: LuaTable = match self.lua.globals().get("_rift_commands") {
            Ok(t) => t,
            Err(_) => return false,
        };
        let entry: Option<LuaTable> = match cmds.get(name) {
            Ok(v) => v,
            Err(_) => return false,
        };
        let Some(entry) = entry else {
            return false;
        };
        let plugin = Self::entry_plugin(&entry);
        if self.is_disabled(plugin.as_deref()) {
            return false;
        }
        let handler: LuaFunction = match entry.get("fn") {
            Ok(f) => f,
            Err(_) => return false,
        };
        let Ok(args_table) = self.lua.create_table() else {
            return false;
        };
        for (i, arg) in args.iter().enumerate() {
            let _ = args_table.set(i + 1, arg.as_str());
        }
        if let Err(e) = self.call_plugin(plugin.as_deref(), Self::USER_CALL_BUDGET, || {
            handler.call::<()>(args_table)
        }) {
            self.report_error(plugin.as_deref(), name, &e);
        }
        true
    }

    /// Returns all Lua-registered command names, descriptions, and arg types.
    #[must_use]
    pub(super) fn command_list(&self) -> Vec<(String, String, Option<String>)> {
        registered_commands(&self.lua)
    }

    /// Execute a plugin action registered via `rift.register_action`.
    /// Returns `true` if a handler was found and called.
    #[must_use]
    pub(super) fn execute_action(&self, id: &str) -> bool {
        let actions: LuaTable = match self.lua.globals().get("_rift_actions") {
            Ok(t) => t,
            Err(_) => return false,
        };
        let entry: Option<LuaTable> = match actions.get(id) {
            Ok(v) => v,
            Err(_) => return false,
        };
        let Some(entry) = entry else {
            return false;
        };
        let plugin = Self::entry_plugin(&entry);
        if self.is_disabled(plugin.as_deref()) {
            return false;
        }
        let handler: LuaFunction = match entry.get("fn") {
            Ok(f) => f,
            Err(_) => return false,
        };
        let Ok(ctx) = self.action_context() else {
            return false;
        };
        if let Err(e) = self.call_plugin(plugin.as_deref(), Self::USER_CALL_BUDGET, || {
            handler.call::<()>(ctx)
        }) {
            self.report_error(plugin.as_deref(), id, &e);
        }
        true
    }

    pub(super) fn load_file(&self, path: &std::path::Path) -> Option<String> {
        self.load_labeled(path, Some(&plugin_identity(path)))
    }

    pub(super) fn load_user_file(&self, path: &std::path::Path) -> Option<String> {
        self.load_labeled(path, None)
    }

    #[cfg(test)]
    pub(super) fn load_dir(&self, dir: &std::path::Path) -> Vec<String> {
        plugin_files(dir)
            .iter()
            .filter_map(|path| self.load_file(path))
            .collect()
    }

    fn load_labeled(&self, path: &std::path::Path, plugin: Option<&str>) -> Option<String> {
        let label = path.to_string_lossy().replace('\\', "/");
        let error = self.run_plugin_file(path, &label, plugin);
        if let Ok(load_errors) = self.lua.globals().get::<LuaTable>("_rift_load_errors") {
            let key = plugin.unwrap_or(label.as_str());
            let _ = load_errors.set(key, error.as_deref());
        }
        error
    }

    pub(super) fn register_plugin_origin(
        &self,
        name: &str,
        origin: crate::plugin::PluginGeneration,
    ) {
        self.shared
            .borrow_mut()
            .plugin_origins
            .insert(name.to_owned(), origin);
    }

    fn run_plugin_file(
        &self,
        path: &std::path::Path,
        label: &str,
        plugin: Option<&str>,
    ) -> Option<String> {
        let src = match std::fs::read_to_string(path) {
            Ok(s) => s,
            Err(e) => return Some(format!("lua: failed to read {}: {}", path.display(), e)),
        };
        let env = match self.plugin_environment(label) {
            Ok(env) => env,
            Err(e) => return Some(format!("lua: {}: {}", path.display(), e)),
        };
        self.with_current_plugin(plugin, || {
            self.call_budgeted(Self::USER_CALL_BUDGET, || {
                self.exec_plugin_chunk(&src, label, env)
            })
        })
        .err()
        .map(|e| format!("lua: {}: {}", path.display(), e))
    }

    pub(super) fn has_queued_mutations(&self) -> bool {
        !self.shared.borrow().mutations.is_empty()
    }

    pub(super) fn has_annotation_hook(&self, enter: bool, kind: &str) -> bool {
        let table_name = if enter {
            "_rift_enter_handlers"
        } else {
            "_rift_leave_handlers"
        };
        self.lua
            .globals()
            .get::<LuaTable>(table_name)
            .and_then(|handlers| handlers.get::<Option<LuaTable>>(kind))
            .is_ok_and(|entry| {
                entry.is_some_and(|entry| {
                    entry.get::<LuaFunction>("fn").is_ok()
                        && !self.is_disabled(Self::entry_plugin(&entry).as_deref())
                })
            })
    }

    fn exec_plugin_chunk(&self, src: &str, name: &str, env: LuaTable) -> LuaResult<()> {
        let globals = self.lua.globals();
        let previous: LuaValue = globals.get("_rift_current_plugin_file")?;
        globals.set("_rift_current_plugin_file", name)?;
        let result = self
            .lua
            .load(src)
            .set_name(name)
            .set_environment(env)
            .exec();
        globals.set("_rift_current_plugin_file", previous)?;
        result
    }

    fn plugin_environment(&self, name: &str) -> LuaResult<LuaTable> {
        let env = self.lua.create_table()?;
        env.set("_rift_current_plugin_file", name)?;
        let meta = self.lua.create_table()?;
        meta.set("__index", self.lua.globals())?;
        env.set_metatable(Some(meta))?;
        Ok(env)
    }

    #[must_use]
    pub(super) fn drain_tagged_mutations(
        &self,
    ) -> Vec<(Option<crate::plugin::PluginGeneration>, PluginMutation)> {
        self.shared.borrow_mut().mutations.take()
    }

    #[cfg(test)]
    #[must_use]
    pub(super) fn drain_mutations(&self) -> Vec<PluginMutation> {
        self.drain_tagged_mutations()
            .into_iter()
            .map(|(_, m)| m)
            .collect()
    }

    /// Execute a string of Lua code. Returns an error string on failure.
    #[must_use]
    pub(super) fn exec(&self, code: &str) -> Option<String> {
        self.call_budgeted(Self::USER_CALL_BUDGET, || self.lua.load(code).exec())
            .err()
            .map(|e| format!("[lua] {e}"))
    }
}

impl std::fmt::Debug for LuaHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LuaHost").finish_non_exhaustive()
    }
}

#[path = "lua_annotations.rs"]
mod annotations_api;

#[path = "lua_annotate.rs"]
mod annotate_api;

#[path = "lua_diagnostic.rs"]
mod diagnostic_api;

#[path = "lua_buffers.rs"]
mod buffers_api;

#[path = "lua_handles.rs"]
pub(super) mod handles_api;

#[path = "lua_editor.rs"]
mod editor_api;

#[path = "lua_windows.rs"]
mod windows_api;

#[path = "lua_options.rs"]
mod options_api;

#[path = "lua_plugin_options.rs"]
mod plugin_options_api;

#[path = "lua_events.rs"]
mod events_api;

#[path = "lua_actions.rs"]
mod actions_api;

#[path = "lua_files.rs"]
mod files_api;

#[path = "lua_floats.rs"]
mod floats_api;

#[path = "lua_jobs.rs"]
mod jobs_api;

#[cfg(test)]
#[path = "lua_jobs_tests.rs"]
mod jobs_tests;

#[path = "lua_lsp.rs"]
mod lsp_api;

#[path = "lua_highlight.rs"]
mod highlight_api;

#[path = "lua_timers.rs"]
mod timer_api;

#[path = "lua_search.rs"]
mod search_api;

#[path = "lua_ui.rs"]
mod ui_api;

#[cfg(test)]
#[path = "lua_search_tests.rs"]
mod search_tests;

#[cfg(feature = "treesitter")]
#[path = "lua_treesitter.rs"]
mod treesitter_api;

#[cfg(not(feature = "treesitter"))]
mod treesitter_api {
    use mlua::prelude::*;

    pub(super) fn register(
        lua: &Lua,
        api: &LuaTable,
        _shared: &std::rc::Rc<std::cell::RefCell<super::LuaSharedState>>,
    ) -> LuaResult<()> {
        let ts = lua.create_table()?;
        let meta = lua.create_table()?;
        meta.set(
            "__index",
            lua.create_function(|lua, (_, name): (LuaTable, String)| {
                lua.create_function(move |_, _: LuaMultiValue| -> LuaResult<()> {
                    Err(LuaError::RuntimeError(format!(
                        "rift.treesitter.{name}: tree-sitter support is not compiled in"
                    )))
                })
            })?,
        )?;
        ts.set_metatable(Some(meta))?;
        api.set("treesitter", ts)
    }
}

#[cfg(test)]
#[path = "lua_host_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "lua_files_tests.rs"]
mod files_tests;

#[cfg(test)]
#[path = "lua_plugin_tests.rs"]
mod plugin_tests;

#[cfg(test)]
#[path = "lua_services_tests.rs"]
mod services_tests;

#[cfg(all(test, feature = "lsp"))]
#[path = "lua_lsp_tests.rs"]
mod lsp_tests;
