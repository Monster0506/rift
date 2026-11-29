use std::cell::RefCell;
use std::rc::Rc;

use mlua::prelude::*;

use super::{BufSnapshot, LuaSharedState, PluginMutation};
use crate::buffer::TextBuffer;
use crate::character::Character;
use crate::document::ops::TextEdit;
use crate::document::DocumentId;
use crate::plugin::lua_value::{lua_index, lua_int, value_from_lua, value_into_lua};

const REGISTRY_KEY: &str = "rift.buf_handles";

pub(super) struct BufHandle {
    id: u64,
}

impl mlua::UserData for BufHandle {
    fn add_fields<F: mlua::UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("id", |_, this| Ok(lua_int(this.id)));
    }

    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("is_valid", |lua, this, ()| is_open(lua, this.id));
        methods.add_method("info", |lua, this, ()| info(lua, this.id));
        methods.add_method(
            "lines",
            |lua, this, (first, last): (Option<i64>, Option<i64>)| lines(lua, this.id, first, last),
        );
        methods.add_method("var", |lua, this, key: String| var(lua, this.id, &key));
        methods.add_method("set_var", |lua, this, (key, value): (String, LuaValue)| {
            set_var(lua, this.id, key, &value)
        });
        methods.add_method(
            "undo",
            |lua, this, (count, callback): (Option<i64>, Option<LuaFunction>)| {
                step_history(lua, this.id, count, callback.as_ref(), false)
            },
        );
        methods.add_method(
            "redo",
            |lua, this, (count, callback): (Option<i64>, Option<LuaFunction>)| {
                step_history(lua, this.id, count, callback.as_ref(), true)
            },
        );
        methods.add_method("undo_break", |lua, this, ()| {
            queue_history(
                lua,
                this.id,
                PluginMutation::UndoBreak {
                    buf: DocumentId::new(this.id),
                },
                false,
            )
        });
        methods.add_method(
            "undo_goto",
            |lua, this, (seq, callback): (i64, Option<LuaFunction>)| {
                if callback.is_some() {
                    return Err(LuaError::RuntimeError(
                        "b:undo_goto callbacks are not supported yet".into(),
                    ));
                }
                let seq = u64::try_from(seq)
                    .map_err(|_| LuaError::RuntimeError("sequence out of range".into()))?;
                queue_history(
                    lua,
                    this.id,
                    PluginMutation::UndoGoto {
                        buf: DocumentId::new(this.id),
                        seq,
                    },
                    true,
                )
            },
        );
        methods.add_method("undo_join", |lua, this, ()| {
            unsupported(lua, this.id, "b:undo_join")
        });
        methods.add_method("undo_tree", |lua, this, _callback: Option<LuaFunction>| {
            unsupported(lua, this.id, "b:undo_tree")
        });
        methods.add_method("text", |lua, this, range: Option<LuaTable>| {
            text(lua, this.id, range.as_ref())
        });
        methods.add_method(
            "set_text",
            |lua, this, (range, text): (LuaTable, String)| set_text(lua, this.id, range, text),
        );
        methods.add_method("apply_edits", |lua, this, edits: LuaTable| {
            apply_edits(lua, this.id, &edits)
        });
        methods.add_method("selection", |lua, this, ()| selection(lua, this.id));
        methods.add_method("selection_text", |lua, this, ()| {
            selection_text(lua, this.id)
        });
        methods.add_method("set_selection", |lua, this, regions: LuaTable| {
            set_selection(lua, this.id, &regions)
        });
        methods.add_method("offset", |lua, this, pos: LuaTable| {
            byte_offset(lua, this.id, &pos)
        });
        methods.add_method("pos", |lua, this, offset: i64| pos_at(lua, this.id, offset));
        methods.add_method(
            "close",
            |lua, this, (opts, callback): (Option<LuaTable>, Option<LuaFunction>)| {
                close(lua, this.id, opts, callback.as_ref())
            },
        );
        methods.add_meta_method(LuaMetaMethod::ToString, |_, this, ()| {
            Ok(format!("buf:{}", this.id))
        });
    }
}

pub(super) fn is_open(lua: &Lua, id: u64) -> LuaResult<bool> {
    let shared = lua
        .app_data_ref::<Rc<RefCell<LuaSharedState>>>()
        .ok_or_else(|| LuaError::RuntimeError("plugin state unavailable".into()))?;
    let open = shared.borrow().snapshot(id).is_some();
    Ok(open)
}

fn read_open<T>(
    lua: &Lua,
    id: u64,
    read: impl FnOnce(&LuaSharedState, &BufSnapshot) -> LuaResult<T>,
) -> LuaResult<T> {
    let shared = lua
        .app_data_ref::<Rc<RefCell<LuaSharedState>>>()
        .ok_or_else(|| LuaError::RuntimeError("plugin state unavailable".into()))?;
    let state = shared.borrow();
    let snap = state
        .snapshot(id)
        .ok_or_else(|| state.missing(id, format!("buffer {id} is closed")))?;
    read(&state, snap)
}

fn var(lua: &Lua, id: u64, key: &str) -> LuaResult<LuaValue> {
    let val = read_open(lua, id, |state, _| {
        Ok(state
            .buffer_vars
            .get(&id)
            .and_then(|vars| vars.get(key))
            .cloned())
    })?;
    val.map_or_else(|| Ok(LuaValue::Nil), |v| value_into_lua(v, lua))
}

fn set_var(lua: &Lua, id: u64, key: String, value: &LuaValue) -> LuaResult<()> {
    let val = value_from_lua(value)?;
    let shared = lua
        .app_data_ref::<Rc<RefCell<LuaSharedState>>>()
        .ok_or_else(|| LuaError::RuntimeError("plugin state unavailable".into()))?;
    let mut state = shared.borrow_mut();
    if state.snapshot(id).is_none() {
        return Err(LuaError::RuntimeError(format!("buffer {id} is closed")));
    }
    if !state.is_active {
        return Err(LuaError::RuntimeError(
            "cannot set buffer var: plugin generation is retired".to_string(),
        ));
    }
    state
        .buffer_vars
        .entry(id)
        .or_default()
        .insert(key.clone(), val.clone());
    state.synced.buffer_vars = None;
    state.mutations.push(PluginMutation::SetBufferVar {
        buf: DocumentId::new(id),
        key,
        value: val,
    });
    Ok(())
}

fn info(lua: &Lua, id: u64) -> LuaResult<LuaTable> {
    read_open(lua, id, |state, snap| {
        let entry = state.buf_list.iter().find(|b| b.id as u64 == id);
        let t = lua.create_table()?;
        t.set("id", lua_int(id))?;
        t.set("path", snap.meta.file_path.clone())?;
        t.set("name", entry.map(|b| b.name.clone()))?;
        t.set("kind", snap.meta.kind.as_str())?;
        t.set("filetype", snap.meta.filetype.clone())?;
        t.set("dirty", snap.meta.is_dirty)?;
        t.set("read_only", entry.is_some_and(|b| b.is_read_only))?;
        t.set("line_ending", snap.options.line_ending().name())?;
        t.set("line_count", lua_int(snap.buffer.get_total_lines()))?;
        t.set("changedtick", lua_int(snap.buffer.revision()))?;
        t.set("can_undo", snap.meta.history.can_undo)?;
        t.set("can_redo", snap.meta.history.can_redo)?;
        t.set("current", entry.is_some_and(|b| b.is_current))?;
        Ok(t)
    })
}

fn lines(lua: &Lua, id: u64, first: Option<i64>, last: Option<i64>) -> LuaResult<LuaTable> {
    read_open(lua, id, |_, snap| {
        let count = lua_int(snap.buffer.get_total_lines());
        let first = first.unwrap_or(1);
        let last = match last.unwrap_or(-1) {
            last if last < 0 => count + last + 1,
            last => last,
        };
        if first < 1 || last > count || first > last + 1 {
            return Err(LuaError::RuntimeError(format!(
                "lines {first}..{last} out of range: buffer {id} has {count} lines"
            )));
        }
        let t = lua.create_table()?;
        for (i, row) in (first..=last).enumerate() {
            let bytes = super::line_bytes(&snap.buffer, lua_index(row - 1));
            t.set(i + 1, lua.create_string(bytes)?)?;
        }
        Ok(t)
    })
}

fn pos_of(table: &LuaTable) -> LuaResult<(i64, i64)> {
    let row: Option<i64> = table.get("row")?;
    let col: Option<i64> = table.get("col")?;
    row.zip(col)
        .ok_or_else(|| LuaError::RuntimeError("position needs row and col".into()))
}

fn out_of_range() -> LuaError {
    LuaError::RuntimeError("position out of range".into())
}

fn char_offset(buffer: &TextBuffer, (row, col): (i64, i64)) -> LuaResult<usize> {
    let row0 = row
        .checked_sub(1)
        .and_then(|r| usize::try_from(r).ok())
        .filter(|&r| r < buffer.get_total_lines())
        .ok_or_else(out_of_range)?;
    let col = usize::try_from(col).map_err(|_| out_of_range())?;
    let char_col = buffer
        .byte_col_to_char_col(row0, col)
        .ok_or_else(out_of_range)?;
    Ok(buffer.line_col_position(row0, char_col))
}

struct Span {
    chars: std::ops::Range<usize>,
    start: (i64, i64),
    stop: (i64, i64),
}

fn span(buffer: &TextBuffer, range: &LuaTable) -> LuaResult<Span> {
    let start = pos_of(&range.get::<LuaTable>("start")?)?;
    let stop = pos_of(&range.get::<LuaTable>("stop")?)?;
    let kind: Option<String> = range.get("kind")?;
    match kind.as_deref().unwrap_or("char") {
        "char" => {
            let s = char_offset(buffer, start)?;
            let e = char_offset(buffer, stop)?;
            if e < s {
                return Err(LuaError::RuntimeError(
                    "range stop is before its start".into(),
                ));
            }
            Ok(Span {
                chars: s..e,
                start,
                stop,
            })
        }
        "line" => {
            let total = i64::try_from(buffer.get_total_lines()).unwrap_or(i64::MAX);
            if start.0 < 1 || start.0 > total || stop.0 < start.0 || stop.0 > total + 1 {
                return Err(out_of_range());
            }
            let first = buffer.line_col_position(lua_index(start.0 - 1), 0);
            let end = if stop.0 > total {
                buffer.len()
            } else {
                buffer.line_col_position(lua_index(stop.0 - 1), 0)
            };
            Ok(Span {
                chars: first..end,
                start: (start.0, 0),
                stop: (stop.0, 0),
            })
        }
        "block" => Err(LuaError::RuntimeError(
            "range kind \"block\" is not supported yet".into(),
        )),
        other => Err(LuaError::RuntimeError(format!(
            "unknown range kind \"{other}\""
        ))),
    }
}

fn text_of(buffer: &TextBuffer, chars: std::ops::Range<usize>) -> String {
    buffer
        .iter_at(chars.start)
        .take(chars.len())
        .map(Character::to_char_lossy)
        .collect()
}

fn end_after(start: (i64, i64), text: &str) -> (i64, i64) {
    match text.rfind('\n') {
        None => (start.0, start.1 + lua_int(text.len())),
        Some(last) => (
            start.0 + lua_int(text.matches('\n').count()),
            lua_int(text.len() - last - 1),
        ),
    }
}

fn map_after(prev: Option<((i64, i64), (i64, i64))>, p: (i64, i64)) -> (i64, i64) {
    match prev {
        None => p,
        Some((old_end, new_end)) if p.0 == old_end.0 => (new_end.0, new_end.1 + (p.1 - old_end.1)),
        Some((old_end, new_end)) => (p.0 + (new_end.0 - old_end.0), p.1),
    }
}

fn text(lua: &Lua, id: u64, range: Option<&LuaTable>) -> LuaResult<String> {
    read_open(lua, id, |_, snap| {
        let chars = match range {
            Some(range) => span(&snap.buffer, range)?.chars,
            None => 0..snap.buffer.len(),
        };
        Ok(text_of(&snap.buffer, chars))
    })
}

fn queue_edits(lua: &Lua, id: u64, edits: &[(LuaTable, String)]) -> LuaResult<Vec<(i64, i64)>> {
    if edits.is_empty() {
        return Ok(Vec::new());
    }
    let shared = lua
        .app_data_ref::<Rc<RefCell<LuaSharedState>>>()
        .ok_or_else(|| LuaError::RuntimeError("plugin state unavailable".into()))?
        .clone();
    let (batch, ends) = {
        let state = shared.borrow();
        if !state.is_active {
            return Err(LuaError::RuntimeError(
                "cannot edit buffer: plugin generation is retired".to_string(),
            ));
        }
        let snap = state
            .snapshot(id)
            .ok_or_else(|| LuaError::RuntimeError(format!("buffer {id} is closed")))?;
        let mut spans = Vec::with_capacity(edits.len());
        for (range, text) in edits {
            spans.push((span(&snap.buffer, range)?, text.as_str()));
        }
        let mut order: Vec<usize> = (0..spans.len()).collect();
        order.sort_by_key(|&i| (spans[i].0.chars.start, i));
        let mut ends = vec![(0, 0); spans.len()];
        let mut prev_end = 0;
        let mut mapped = None;
        for &i in &order {
            let (span, text) = &spans[i];
            if span.chars.start < prev_end {
                return Err(LuaError::RuntimeError("edits overlap".into()));
            }
            prev_end = span.chars.end;
            let new_start = map_after(mapped, span.start);
            let new_end = end_after(new_start, text);
            mapped = Some((span.stop, new_end));
            ends[i] = new_end;
        }
        let batch: Vec<TextEdit> = order
            .iter()
            .rev()
            .map(|&i| {
                let (span, text) = &spans[i];
                TextEdit {
                    start: span.chars.start,
                    end: span.chars.end,
                    text: (*text).to_string(),
                }
            })
            .collect();
        (batch, ends)
    };
    shared
        .borrow_mut()
        .queue_buffer_change(PluginMutation::ReplaceText {
            buf: DocumentId::new(id),
            edits: batch,
        });
    Ok(ends)
}

fn pos_table(lua: &Lua, (row, col): (i64, i64)) -> LuaResult<LuaTable> {
    let t = lua.create_table()?;
    t.set("row", row)?;
    t.set("col", col)?;
    Ok(t)
}

fn set_text(lua: &Lua, id: u64, range: LuaTable, text: String) -> LuaResult<LuaTable> {
    let ends = queue_edits(lua, id, &[(range, text)])?;
    pos_table(lua, ends[0])
}

fn apply_edits(lua: &Lua, id: u64, edits: &LuaTable) -> LuaResult<LuaTable> {
    let mut items = Vec::new();
    for entry in edits.sequence_values::<LuaTable>() {
        let entry = entry?;
        items.push((
            entry.get::<LuaTable>("range")?,
            entry.get::<String>("text")?,
        ));
    }
    let ends = queue_edits(lua, id, &items)?;
    let out = lua.create_table()?;
    for (i, end) in ends.into_iter().enumerate() {
        out.set(i + 1, pos_table(lua, end)?)?;
    }
    Ok(out)
}

fn char_pos(buffer: &TextBuffer, chars: usize) -> (i64, i64) {
    let (row, col) = buffer.char_to_row_byte_col(chars);
    (lua_int(row + 1), lua_int(col))
}

fn kind_name(kind: crate::wrap::RangeKind) -> &'static str {
    match kind {
        crate::wrap::RangeKind::Charwise => "char",
        crate::wrap::RangeKind::Linewise => "line",
        crate::wrap::RangeKind::Blockwise => "block",
    }
}

fn kind_from_name(name: &str) -> LuaResult<crate::wrap::RangeKind> {
    match name {
        "char" => Ok(crate::wrap::RangeKind::Charwise),
        "line" => Ok(crate::wrap::RangeKind::Linewise),
        "block" => Ok(crate::wrap::RangeKind::Blockwise),
        other => Err(LuaError::RuntimeError(format!(
            "unknown range kind \"{other}\""
        ))),
    }
}

fn selection(lua: &Lua, id: u64) -> LuaResult<LuaTable> {
    read_open(lua, id, |_, snap| {
        let out = lua.create_table()?;
        for (i, region) in snap.selection.iter().enumerate() {
            let entry = lua.create_table()?;
            entry.set(
                "anchor",
                pos_table(lua, char_pos(&snap.buffer, region.anchor))?,
            )?;
            entry.set(
                "head",
                pos_table(lua, char_pos(&snap.buffer, region.cursor))?,
            )?;
            entry.set("kind", kind_name(region.kind))?;
            out.set(i + 1, entry)?;
        }
        Ok(out)
    })
}

fn selection_text(lua: &Lua, id: u64) -> LuaResult<LuaTable> {
    read_open(lua, id, |_, snap| {
        let out = lua.create_table()?;
        for (i, region) in snap.selection.iter().enumerate() {
            if region.kind == crate::wrap::RangeKind::Blockwise {
                return Err(LuaError::RuntimeError(
                    "block selection text is not supported yet".into(),
                ));
            }
            let (start, end) = region.buffer_span(&snap.buffer);
            out.set(i + 1, text_of(&snap.buffer, start..end))?;
        }
        Ok(out)
    })
}

fn queue_history(
    lua: &Lua,
    id: u64,
    mutation: PluginMutation,
    after_write_guard: bool,
) -> LuaResult<()> {
    let shared = lua
        .app_data_ref::<Rc<RefCell<LuaSharedState>>>()
        .ok_or_else(|| LuaError::RuntimeError("plugin state unavailable".into()))?;
    let mut state = shared.borrow_mut();
    if state.snapshot(id).is_none() {
        return Err(LuaError::RuntimeError(format!("buffer {id} is closed")));
    }
    if !state.is_active {
        return Err(LuaError::RuntimeError(
            "cannot change history: plugin generation is retired".into(),
        ));
    }
    if after_write_guard && state.written.contains(&id) {
        return Err(LuaError::RuntimeError(
            "cannot undo, redo, or jump after a write in the same callback".into(),
        ));
    }
    state.mutations.push(mutation);
    Ok(())
}

fn step_history(
    lua: &Lua,
    id: u64,
    count: Option<i64>,
    callback: Option<&LuaFunction>,
    redo: bool,
) -> LuaResult<()> {
    if callback.is_some() {
        return Err(LuaError::RuntimeError(format!(
            "b:{} callbacks are not supported yet",
            if redo { "redo" } else { "undo" }
        )));
    }
    let count = match count {
        None => 1,
        Some(count) => u64::try_from(count)
            .ok()
            .filter(|&count| count >= 1)
            .ok_or_else(|| LuaError::RuntimeError("count out of range".into()))?,
    };
    queue_history(
        lua,
        id,
        PluginMutation::UndoBuffer {
            buf: DocumentId::new(id),
            count,
            redo,
        },
        true,
    )
}

fn unsupported(lua: &Lua, id: u64, name: &str) -> LuaResult<()> {
    is_open(lua, id)?;
    Err(LuaError::RuntimeError(format!(
        "{name} is not supported yet"
    )))
}

pub(super) fn cursor_at(lua: &Lua, id: u64, chars: usize) -> LuaResult<LuaTable> {
    read_open(lua, id, |_, snap| {
        pos_table(lua, char_pos(&snap.buffer, chars.min(snap.buffer.len())))
    })
}

pub(super) fn cursor_offset(lua: &Lua, id: u64, pos: &LuaTable) -> LuaResult<usize> {
    read_open(lua, id, |_, snap| char_offset(&snap.buffer, pos_of(pos)?))
}

fn set_selection(lua: &Lua, id: u64, regions: &LuaTable) -> LuaResult<()> {
    let mut entries = Vec::new();
    for entry in regions.sequence_values::<LuaTable>() {
        entries.push(entry?);
    }
    let parsed = read_open(lua, id, |_, snap| {
        entries
            .iter()
            .map(|entry| {
                let anchor = char_offset(&snap.buffer, pos_of(&entry.get::<LuaTable>("anchor")?)?)?;
                let cursor = char_offset(&snap.buffer, pos_of(&entry.get::<LuaTable>("head")?)?)?;
                let kind: Option<String> = entry.get("kind")?;
                Ok(crate::selection::Region {
                    anchor,
                    cursor,
                    kind: kind_from_name(kind.as_deref().unwrap_or("char"))?,
                })
            })
            .collect::<LuaResult<Vec<_>>>()
    })?;
    let shared = lua
        .app_data_ref::<Rc<RefCell<LuaSharedState>>>()
        .ok_or_else(|| LuaError::RuntimeError("plugin state unavailable".into()))?;
    let mut state = shared.borrow_mut();
    if !state.is_active {
        return Err(LuaError::RuntimeError(
            "cannot set selection: plugin generation is retired".to_string(),
        ));
    }
    state.queue_selection(id, parsed);
    Ok(())
}
pub(in crate::plugin) fn buf_value(lua: &Lua, id: u64) -> LuaResult<LuaAnyUserData> {
    let cache =
        if let LuaValue::Table(table) = lua.named_registry_value::<LuaValue>(REGISTRY_KEY)? {
            table
        } else {
            let table = lua.create_table()?;
            lua.set_named_registry_value(REGISTRY_KEY, table.clone())?;
            table
        };
    let key = lua_int(id);
    if let LuaValue::UserData(ud) = cache.raw_get::<LuaValue>(key)? {
        return Ok(ud);
    }
    let ud = lua.create_userdata(BufHandle { id })?;
    cache.raw_set(key, ud.clone())?;
    Ok(ud)
}

pub(super) struct BufArg(pub(super) u64);

impl FromLua for BufArg {
    fn from_lua(value: LuaValue, _lua: &Lua) -> LuaResult<Self> {
        match value {
            LuaValue::Integer(id) => u64::try_from(id)
                .map(Self)
                .map_err(|_| LuaError::RuntimeError(format!("no open buffer {id}"))),
            LuaValue::UserData(ud) => Ok(Self(ud.borrow::<BufHandle>()?.id)),
            other => Err(LuaError::RuntimeError(format!(
                "expected buffer handle or id, got {}",
                other.type_name()
            ))),
        }
    }
}

fn byte_offset(lua: &Lua, id: u64, pos: &LuaTable) -> LuaResult<i64> {
    read_open(lua, id, |_, snap| {
        let chars = char_offset(&snap.buffer, pos_of(pos)?)?;
        Ok(lua_int(snap.buffer.char_to_byte(chars)))
    })
}

fn pos_at(lua: &Lua, id: u64, offset: i64) -> LuaResult<LuaTable> {
    read_open(lua, id, |_, snap| {
        let buffer = &snap.buffer;
        let bytes = usize::try_from(offset)
            .ok()
            .filter(|&b| b <= buffer.byte_len())
            .ok_or_else(out_of_range)?;
        let chars = buffer.byte_to_char(bytes);
        if buffer.char_to_byte(chars) != bytes {
            return Err(out_of_range());
        }
        let (row, col) = buffer.char_to_row_byte_col(chars);
        pos_table(lua, (lua_int(row + 1), lua_int(col)))
    })
}

fn close(
    lua: &Lua,
    id: u64,
    opts: Option<LuaTable>,
    callback: Option<&LuaFunction>,
) -> LuaResult<()> {
    if callback.is_some() {
        return Err(LuaError::RuntimeError(
            "b:close callbacks are not supported yet".into(),
        ));
    }
    let force = match opts {
        Some(table) => table.get::<Option<bool>>("force")?.unwrap_or(false),
        None => false,
    };
    let shared = lua
        .app_data_ref::<Rc<RefCell<LuaSharedState>>>()
        .ok_or_else(|| LuaError::RuntimeError("plugin state unavailable".into()))?;
    let mut state = shared.borrow_mut();
    if !state.is_active {
        return Err(LuaError::RuntimeError(
            "cannot close buffer: plugin generation is retired".into(),
        ));
    }
    if state.snapshot(id).is_none() {
        return Err(LuaError::RuntimeError(format!("buffer {id} is closed")));
    }
    state.closing.insert(id);
    state.mutations.push(PluginMutation::CloseBuffer {
        buf: DocumentId::new(id),
        force,
    });
    Ok(())
}
