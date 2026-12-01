use super::handles_api::{char_offset, pos_of, pos_table, read_open, shared_state};
use super::{
    anchor_view, build_presentation, highlight_api, parse_style, BufSnapshot, LuaSharedState,
};
use crate::annotations::presentation::{FaceRef, Presentation};
use crate::annotations::value::Value;
use crate::annotations::AnnotationOwner;
use crate::buffer::TextBuffer;
use crate::document::DocumentId;
use crate::plugin::lua_state::AnnotationView;
use crate::plugin::lua_value::{lua_int, value_from_lua_table, value_into_lua};
use crate::plugin::{
    annotation_owner, AnnotationAnchorSpec, AnnotationScope, AnnotationSpec, PluginMutation,
};
use mlua::prelude::*;
use std::sync::Arc;

const RESERVED_KINDS: [&str; 6] = ["lsp.", "git.", "ui.", "fs.", "buffer.", "plugin."];
const ANNOTATE_FIELDS: [&str; 13] = [
    "ns",
    "kind",
    "range",
    "pos",
    "row",
    "face",
    "style",
    "adornment",
    "payload",
    "actions",
    "visible",
    "stickiness",
    "priority",
];
const ENTRY_FIELDS: [&str; 12] = [
    "kind",
    "range",
    "pos",
    "row",
    "face",
    "style",
    "adornment",
    "payload",
    "actions",
    "visible",
    "stickiness",
    "priority",
];
const PATCH_FIELDS: [&str; 6] = [
    "payload",
    "visible",
    "face",
    "style",
    "adornment",
    "priority",
];
const QUERY_FIELDS: [&str; 5] = ["id", "ns", "kind", "range", "pos"];
const REMOVE_FIELDS: [&str; 3] = ["id", "ns", "kind"];

pub(super) fn error(message: impl Into<String>) -> LuaError {
    LuaError::RuntimeError(message.into())
}

pub(super) fn check_fields(table: &LuaTable, allowed: &[&str], what: &str) -> LuaResult<()> {
    for pair in table.pairs::<LuaValue, LuaValue>() {
        match pair?.0 {
            LuaValue::String(key) => {
                let key = key.to_str()?;
                if !allowed.contains(&&*key) {
                    return Err(error(format!("unknown field \"{key}\" in {what}")));
                }
            }
            other => {
                return Err(error(format!(
                    "{what} fields must be strings, got {}",
                    other.type_name()
                )))
            }
        }
    }
    Ok(())
}

pub(super) fn check_namespace(ns: &str) -> LuaResult<()> {
    if ns.is_empty() {
        return Err(error("annotation namespace must not be empty"));
    }
    if ns.contains('/') {
        return Err(error(format!(
            "annotation namespace \"{ns}\" must not contain \"/\""
        )));
    }
    Ok(())
}

fn check_kind(kind: &str) -> LuaResult<()> {
    if kind.is_empty() {
        return Err(error("annotation kind must not be empty"));
    }
    if let Some(prefix) = RESERVED_KINDS.iter().find(|p| kind.starts_with(**p)) {
        return Err(error(format!(
            "annotation kind \"{kind}\" uses the reserved prefix \"{prefix}\""
        )));
    }
    Ok(())
}

fn check_adornment(opts: &LuaTable) -> LuaResult<()> {
    let Some(adornment) = opts.get::<Option<LuaTable>>("adornment")? else {
        return Ok(());
    };
    match adornment.get::<Option<String>>("placement")?.as_deref() {
        None | Some("leading" | "trailing" | "overlay" | "conceal") => Ok(()),
        Some("gutter") => Err(error("adornment placement \"gutter\" is not supported yet")),
        Some(other) => Err(error(format!(
            "unknown adornment placement \"{other}\": use leading, trailing, overlay or conceal"
        ))),
    }
}

pub(super) fn open_for_write<'a>(
    state: &'a LuaSharedState,
    buf: u64,
    what: &str,
) -> LuaResult<&'a BufSnapshot> {
    if !state.is_active {
        return Err(error(format!(
            "cannot {what}: plugin generation is retired"
        )));
    }
    state
        .snapshot(buf)
        .ok_or_else(|| state.missing(buf, format!("buffer {buf} is closed")))
}

fn byte_at(snap: &BufSnapshot, pos: &LuaTable) -> LuaResult<usize> {
    let chars = char_offset(&snap.buffer, pos_of(pos)?)?;
    Ok(snap.buffer.char_to_byte(chars))
}

pub(super) fn span_bytes(snap: &BufSnapshot, range: &LuaTable) -> LuaResult<(usize, usize)> {
    let edge = |name: &str| -> LuaResult<usize> {
        let pos = range
            .get::<Option<LuaTable>>(name)?
            .ok_or_else(|| error("range needs start and stop"))?;
        byte_at(snap, &pos)
    };
    let (start, stop) = (edge("start")?, edge("stop")?);
    if stop < start {
        return Err(error("range stop is before its start"));
    }
    Ok((start, stop))
}

pub(super) fn row_col(buffer: &TextBuffer, offset: usize) -> (i64, i64) {
    let chars = buffer.byte_to_char(offset.min(buffer.byte_len()));
    let (row, col) = buffer.char_to_row_byte_col(chars);
    (lua_int(row + 1), lua_int(col))
}

fn row_of(buffer: &TextBuffer, offset: usize) -> usize {
    buffer
        .char_to_row_byte_col(buffer.byte_to_char(offset.min(buffer.byte_len())))
        .0
}

fn anchor_of(snap: &BufSnapshot, opts: &LuaTable) -> LuaResult<AnnotationAnchorSpec> {
    let range = opts.get::<Option<LuaTable>>("range")?;
    let pos = opts.get::<Option<LuaTable>>("pos")?;
    let row = opts.get::<Option<i64>>("row")?;
    match (range, pos, row) {
        (Some(range), None, None) => {
            let (start, stop) = span_bytes(snap, &range)?;
            Ok(AnnotationAnchorSpec::Range(start, stop))
        }
        (None, Some(pos), None) => Ok(AnnotationAnchorSpec::Point(byte_at(snap, &pos)?)),
        (None, None, Some(row)) => {
            let total = snap.buffer.get_total_lines();
            usize::try_from(row - 1)
                .ok()
                .filter(|row0| *row0 < total)
                .map(AnnotationAnchorSpec::Line)
                .ok_or_else(|| error(format!("row {row} out of range: buffer has {total} lines")))
        }
        _ => Err(error("annotation needs exactly one of range, pos or row")),
    }
}

fn parse_actions(opts: &LuaTable) -> LuaResult<Vec<(String, bool)>> {
    let Some(list) = opts.get::<Option<LuaTable>>("actions")? else {
        return Ok(Vec::new());
    };
    list.sequence_values::<LuaValue>()
        .map(|entry| match entry? {
            LuaValue::String(verb) => Ok((verb.to_str()?.to_string(), false)),
            LuaValue::Table(action) => {
                let verb = action
                    .get::<Option<String>>("verb")?
                    .ok_or_else(|| error("action needs a verb"))?;
                let default = action.get::<Option<bool>>("default")?.unwrap_or(false);
                Ok((verb, default))
            }
            other => Err(error(format!(
                "action must be a verb or a table, got {}",
                other.type_name()
            ))),
        })
        .collect()
}

fn parse_payload(value: LuaValue) -> LuaResult<Option<Value>> {
    match value {
        LuaValue::Nil => Ok(None),
        LuaValue::Table(table) => Ok(Some(value_from_lua_table(&table)?)),
        other => Err(error(format!(
            "payload must be a table, got {}",
            other.type_name()
        ))),
    }
}

fn parse_spec(snap: &BufSnapshot, opts: &LuaTable, allowed: &[&str]) -> LuaResult<AnnotationSpec> {
    check_fields(opts, allowed, "annotation")?;
    let kind = opts
        .get::<Option<String>>("kind")?
        .ok_or_else(|| error("annotation needs a kind"))?;
    check_kind(&kind)?;
    check_adornment(opts)?;
    let stickiness = opts.get::<Option<String>>("stickiness")?;
    if let Some(value) = stickiness.as_deref() {
        if !matches!(value, "persist" | "delete") {
            return Err(error(format!(
                "unknown stickiness \"{value}\": use persist or delete"
            )));
        }
    }
    Ok(AnnotationSpec {
        anchor: anchor_of(snap, opts)?,
        payload: parse_payload(opts.get("payload")?)?.unwrap_or(Value::Null),
        presentation: build_presentation(opts)?,
        actions: parse_actions(opts)?,
        visible: opts.get::<Option<bool>>("visible")?.unwrap_or(true),
        stickiness,
        kind,
    })
}

fn local_view(
    id: u64,
    spec: &AnnotationSpec,
    owner: &AnnotationOwner,
    namespace: Option<Arc<str>>,
) -> AnnotationView {
    let (anchor, start, end) = anchor_view(&spec.anchor);
    AnnotationView {
        id,
        kind: Arc::from(spec.kind.as_str()),
        owner: owner.as_str(),
        plugin: match owner {
            AnnotationOwner::Plugin(name) => Some(Arc::clone(name)),
            _ => None,
        },
        namespace,
        anchor,
        start,
        end,
        payload: spec.payload.clone(),
        visible: spec.visible,
        interactive: !spec.actions.is_empty(),
    }
}

fn queue_add(state: &mut LuaSharedState, buf: u64, ns: Option<&str>, spec: AnnotationSpec) -> u64 {
    let owner = annotation_owner(None, state.current_plugin.as_deref());
    let namespace: Option<Arc<str>> = ns.map(Arc::from);
    let id = state
        .bufs
        .get(&buf)
        .map_or(1, |snap| snap.next_annotation_id);
    let view = local_view(id, &spec, &owner, namespace.clone());
    state.edit_local_snapshot(buf, |snap| {
        snap.next_annotation_id += 1;
        snap.annotations.push(view);
    });
    state.mutations.push(PluginMutation::AddAnnotation {
        buf: DocumentId::new(buf),
        id,
        kind: spec.kind,
        anchor: spec.anchor,
        payload: spec.payload,
        presentation: spec.presentation,
        actions: spec.actions,
        visible: spec.visible,
        stickiness: spec.stickiness,
        owner,
        namespace,
    });
    id
}

fn same_owner(view: &AnnotationView, plugin: Option<&str>) -> bool {
    match plugin {
        Some(name) => view.plugin.as_deref() == Some(name),
        None => view.owner == "user",
    }
}

pub(super) fn queue_set(
    state: &mut LuaSharedState,
    buf: u64,
    ns: String,
    specs: Vec<AnnotationSpec>,
) {
    let plugin = state.current_plugin.clone();
    let owner = annotation_owner(None, plugin.as_deref());
    let scoped: Arc<str> = Arc::from(ns.as_str());
    let first = state
        .bufs
        .get(&buf)
        .map_or(1, |snap| snap.next_annotation_id);
    let views: Vec<AnnotationView> = (first..)
        .zip(&specs)
        .map(|(id, spec)| local_view(id, spec, &owner, Some(Arc::clone(&scoped))))
        .collect();
    state.edit_local_snapshot(buf, |snap| {
        snap.annotations.retain(|view| {
            !(same_owner(view, plugin.as_deref()) && view.namespace.as_deref() == Some(&*scoped))
        });
        snap.next_annotation_id += views.len() as u64;
        snap.annotations.extend(views);
    });
    state.mutations.push(PluginMutation::SetAnnotations {
        buf: DocumentId::new(buf),
        owner,
        namespace: ns,
        items: specs,
    });
}

pub(super) fn annotate(lua: &Lua, buf: u64, opts: &LuaTable) -> LuaResult<u64> {
    let shared = shared_state(lua)?;
    let (ns, spec) = {
        let state = shared.borrow();
        let snap = open_for_write(&state, buf, "annotate buffer")?;
        let ns = opts.get::<Option<String>>("ns")?;
        if let Some(ns) = &ns {
            check_namespace(ns)?;
        }
        (ns, parse_spec(snap, opts, &ANNOTATE_FIELDS)?)
    };
    let id = queue_add(&mut shared.borrow_mut(), buf, ns.as_deref(), spec);
    Ok(id)
}

pub(super) fn set_annotations(lua: &Lua, buf: u64, ns: String, list: &LuaTable) -> LuaResult<()> {
    check_namespace(&ns)?;
    let shared = shared_state(lua)?;
    let specs = {
        let state = shared.borrow();
        let snap = open_for_write(&state, buf, "set annotations")?;
        list.sequence_values::<LuaTable>()
            .map(|entry| parse_spec(snap, &entry?, &ENTRY_FIELDS))
            .collect::<LuaResult<Vec<_>>>()?
    };
    queue_set(&mut shared.borrow_mut(), buf, ns, specs);
    Ok(())
}

pub(super) fn update_annotation(lua: &Lua, buf: u64, id: u64, patch: &LuaTable) -> LuaResult<()> {
    check_fields(patch, &PATCH_FIELDS, "annotation patch")?;
    check_adornment(patch)?;
    let payload = parse_payload(patch.get("payload")?)?;
    let visible = patch.get::<Option<bool>>("visible")?;
    let presentation = build_presentation(patch)?;
    let shared = shared_state(lua)?;
    let mut state = shared.borrow_mut();
    open_for_write(&state, buf, "update annotation")?;
    let plugin = state.current_plugin.clone();
    let owned = match state.annotations(buf).iter().find(|view| view.id == id) {
        None => return Err(error(format!("no annotation {id} in buffer {buf}"))),
        Some(view) => plugin.is_none() || same_owner(view, plugin.as_deref()),
    };
    if !owned {
        return Err(error(format!(
            "annotation {id} belongs to another owner and cannot be updated"
        )));
    }
    state.edit_local_snapshot(buf, |snap| {
        if let Some(view) = snap.annotations.iter_mut().find(|view| view.id == id) {
            if let Some(payload) = &payload {
                view.payload = payload.clone();
            }
            if let Some(visible) = visible {
                view.visible = visible;
            }
        }
    });
    state.mutations.push(PluginMutation::UpdateAnnotation {
        buf: DocumentId::new(buf),
        id,
        payload,
        visible,
        presentation,
        scope: AnnotationScope::of_caller(plugin.as_deref()),
    });
    Ok(())
}

fn owner_name(view: &AnnotationView) -> Option<&str> {
    view.plugin
        .as_deref()
        .or_else(|| (view.owner == "user").then_some("user"))
}

struct Span {
    start: usize,
    end: usize,
    first_row: usize,
    last_row: usize,
}

impl Span {
    fn new(buffer: &TextBuffer, start: usize, end: usize) -> Self {
        let end = end.max(start + 1);
        Self {
            start,
            end,
            first_row: row_of(buffer, start),
            last_row: row_of(buffer, end),
        }
    }

    fn overlaps(&self, view: &AnnotationView) -> bool {
        match view.anchor {
            "line" => (self.first_row..=self.last_row).contains(&view.start),
            "point" => (self.start..self.end).contains(&view.start),
            _ => view.start < self.end && view.end > self.start,
        }
    }
}

#[derive(Default)]
struct Filter {
    id: Option<u64>,
    kind: Option<String>,
    ns: Option<(Option<String>, String)>,
    span: Option<Span>,
}

impl Filter {
    fn parse(
        snap: &BufSnapshot,
        table: &LuaTable,
        allowed: &[&str],
        caller: Option<&str>,
    ) -> LuaResult<Self> {
        check_fields(table, allowed, "annotation filter")?;
        let kind = table.get::<Option<String>>("kind")?;
        if kind.as_deref() == Some("") {
            return Err(error("annotation kind filter must not be empty"));
        }
        let ns = match table.get::<Option<String>>("ns")? {
            None => None,
            Some(ns) => Some(match ns.split_once('/') {
                Some((plugin, name)) if !plugin.is_empty() && !name.is_empty() => {
                    (Some(plugin.to_string()), name.to_string())
                }
                Some(_) => return Err(error(format!("invalid namespace \"{ns}\""))),
                None => {
                    check_namespace(&ns)?;
                    (caller.map(str::to_string), ns)
                }
            }),
        };
        let span = match (
            table.get::<Option<LuaTable>>("range")?,
            table.get::<Option<LuaTable>>("pos")?,
        ) {
            (Some(_), Some(_)) => return Err(error("filter takes range or pos, not both")),
            (Some(range), None) => {
                let (start, stop) = span_bytes(snap, &range)?;
                Some(Span::new(&snap.buffer, start, stop))
            }
            (None, Some(pos)) => {
                let at = byte_at(snap, &pos)?;
                Some(Span::new(&snap.buffer, at, at + 1))
            }
            (None, None) => None,
        };
        Ok(Self {
            id: table.get("id")?,
            kind,
            ns,
            span,
        })
    }

    fn matches(&self, view: &AnnotationView) -> bool {
        self.id.is_none_or(|id| view.id == id)
            && self
                .kind
                .as_deref()
                .is_none_or(|kind| view.kind.starts_with(kind))
            && self.ns.as_ref().is_none_or(|(plugin, name)| {
                view.namespace.as_deref() == Some(name.as_str())
                    && plugin
                        .as_deref()
                        .is_none_or(|plugin| owner_name(view) == Some(plugin))
            })
            && self.span.as_ref().is_none_or(|span| span.overlaps(view))
    }
}

fn view_table(lua: &Lua, buffer: &TextBuffer, view: &AnnotationView) -> LuaResult<LuaTable> {
    let table = lua.create_table()?;
    table.set("id", view.id)?;
    table.set("kind", view.kind.as_ref())?;
    table.set("owner", view.owner)?;
    if let Some(plugin) = &view.plugin {
        table.set("plugin", plugin.as_ref())?;
    }
    if let Some(ns) = &view.namespace {
        table.set("ns", ns.as_ref())?;
    }
    table.set("visible", view.visible)?;
    table.set("interactive", view.interactive)?;
    match view.anchor {
        "line" => table.set("row", lua_int(view.start + 1))?,
        "point" => table.set("pos", pos_table(lua, row_col(buffer, view.start))?)?,
        _ => {
            let range = lua.create_table()?;
            range.set("start", pos_table(lua, row_col(buffer, view.start))?)?;
            range.set("stop", pos_table(lua, row_col(buffer, view.end))?)?;
            table.set("range", range)?;
        }
    }
    let payload = value_into_lua(view.payload.clone(), lua)?;
    if !payload.is_nil() {
        table.set("payload", payload)?;
    }
    Ok(table)
}

pub(super) fn annotations(lua: &Lua, buf: u64, filter: Option<&LuaTable>) -> LuaResult<LuaTable> {
    read_open(lua, buf, |state, snap| {
        let filter = match filter {
            Some(table) => {
                Filter::parse(snap, table, &QUERY_FIELDS, state.current_plugin.as_deref())?
            }
            None => Filter::default(),
        };
        let out = lua.create_table()?;
        for view in snap.annotations.iter().filter(|view| filter.matches(view)) {
            out.push(view_table(lua, &snap.buffer, view)?)?;
        }
        Ok(out)
    })
}

pub(super) fn unannotate(lua: &Lua, buf: u64, filter: Option<&LuaTable>) -> LuaResult<usize> {
    let filter =
        filter.ok_or_else(|| error("b:unannotate needs at least one of id, ns or kind"))?;
    check_fields(filter, &REMOVE_FIELDS, "b:unannotate")?;
    let ns = filter.get::<Option<String>>("ns")?;
    if let Some(ns) = &ns {
        check_namespace(ns)?;
    }
    let id = filter.get::<Option<u64>>("id")?;
    let kind = filter.get::<Option<String>>("kind")?;
    if id.is_none() && ns.is_none() && kind.is_none() {
        return Err(error("b:unannotate needs at least one of id, ns or kind"));
    }
    let shared = shared_state(lua)?;
    let parsed = {
        let state = shared.borrow();
        let snap = open_for_write(&state, buf, "unannotate buffer")?;
        Filter::parse(
            snap,
            filter,
            &REMOVE_FIELDS,
            state.current_plugin.as_deref(),
        )?
    };
    let mut state = shared.borrow_mut();
    let plugin = state.current_plugin.clone();
    let mut removed = 0;
    state.edit_local_snapshot(buf, |snap| {
        let before = snap.annotations.len();
        snap.annotations.retain(|view| {
            !((plugin.is_none() || same_owner(view, plugin.as_deref())) && parsed.matches(view))
        });
        removed = before - snap.annotations.len();
    });
    state.mutations.push(PluginMutation::Unannotate {
        buf: DocumentId::new(buf),
        scope: AnnotationScope::of_caller(plugin.as_deref()),
        id,
        namespace: ns,
        kind_prefix: kind,
    });
    Ok(removed)
}

#[cfg_attr(not(feature = "treesitter"), allow(unused_variables))]
fn decoration_range(snap: &BufSnapshot, buf: u64, range: &LuaValue) -> LuaResult<(usize, usize)> {
    match range {
        LuaValue::Table(table) => span_bytes(snap, table),
        #[cfg(feature = "treesitter")]
        LuaValue::UserData(node) => {
            let (node_buf, bytes) = super::treesitter_api::node_extent(node)
                .ok_or_else(|| error("decorate range must be a range table or a node"))?;
            if node_buf.is_some_and(|node_buf| node_buf != buf) {
                return Err(error(format!("node does not belong to buffer {buf}")));
            }
            let len = snap.buffer.byte_len();
            Ok((bytes.start.min(len), bytes.end.min(len)))
        }
        other => Err(error(format!(
            "decorate range must be a range table or a node, got {}",
            other.type_name()
        ))),
    }
}

pub(super) fn decorate(
    lua: &Lua,
    buf: u64,
    ns: &str,
    range: &LuaValue,
    how: &LuaValue,
    opts: Option<&LuaTable>,
) -> LuaResult<u64> {
    check_namespace(ns)?;
    let priority = match opts {
        Some(opts) => {
            check_fields(opts, &["priority"], "decorate options")?;
            opts.get::<Option<i32>>("priority")?.unwrap_or(0)
        }
        None => 0,
    };
    let presentation = match how {
        LuaValue::String(group) => {
            Presentation::with_face(FaceRef::new(highlight_api::group_name(&group.to_str()?)?))
        }
        LuaValue::Table(style) => Presentation::with_style(parse_style(style)?),
        other => {
            return Err(error(format!(
                "decorate needs a group name or a style table, got {}",
                other.type_name()
            )))
        }
    }
    .with_priority(priority);
    let shared = shared_state(lua)?;
    let (start, stop) = {
        let state = shared.borrow();
        let snap = open_for_write(&state, buf, "decorate buffer")?;
        decoration_range(snap, buf, range)?
    };
    let spec = AnnotationSpec {
        kind: "highlight".to_string(),
        anchor: AnnotationAnchorSpec::Range(start, stop),
        payload: Value::Null,
        presentation: Some(presentation),
        actions: Vec::new(),
        visible: true,
        stickiness: None,
    };
    let id = queue_add(&mut shared.borrow_mut(), buf, Some(ns), spec);
    Ok(id)
}
