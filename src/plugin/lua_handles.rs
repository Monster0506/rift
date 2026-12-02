use std::cell::RefCell;
use std::rc::Rc;

use mlua::prelude::*;

use super::{annotate_api, BufSnapshot, LuaSharedState, PluginMutation};
use crate::buffer::TextBuffer;
use crate::character::Character;
use crate::document::ops::TextEdit;
use crate::document::DocumentId;
use crate::plugin::lua_value::{lua_index, lua_int, value_from_lua, value_into_lua};

#[path = "lua_find.rs"]
mod find;

const REGISTRY_KEY: &str = "rift.buf_handles";

pub(super) struct BufHandle {
    id: u64,
}

impl mlua::UserData for BufHandle {
    fn add_fields<F: mlua::UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("id", |_, this| Ok(lua_int(this.id)));
    }

    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        add_read_methods(methods);
        add_history_methods(methods);
        add_text_methods(methods);
        add_line_methods(methods);
        add_file_methods(methods);
        add_search_methods(methods);
        add_annotation_methods(methods);
        add_lsp_methods(methods);
        methods.add_meta_method(LuaMetaMethod::ToString, |_, this, ()| {
            Ok(format!("buf:{}", this.id))
        });
    }
}

fn add_search_methods<M: mlua::UserDataMethods<BufHandle>>(methods: &mut M) {
    methods.add_method(
        "find",
        |lua, this, (pattern, opts): (String, Option<LuaTable>)| {
            find::find(lua, this.id, &pattern, opts.as_ref())
        },
    );
    methods.add_method(
        "replace",
        |lua, this, (pattern, replacement, opts): (String, String, Option<LuaTable>)| {
            find::replace(lua, this.id, &pattern, &replacement, opts.as_ref())
        },
    );
}

fn add_read_methods<M: mlua::UserDataMethods<BufHandle>>(methods: &mut M) {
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
}

fn add_history_methods<M: mlua::UserDataMethods<BufHandle>>(methods: &mut M) {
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
        queue_history(
            lua,
            this.id,
            PluginMutation::UndoJoin {
                buf: DocumentId::new(this.id),
            },
            false,
        )
    });
    methods.add_method("undo_tree", |lua, this, callback: LuaFunction| {
        queue_undo_tree(lua, this.id, callback)
    });
}

fn add_text_methods<M: mlua::UserDataMethods<BufHandle>>(methods: &mut M) {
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
}

fn add_line_methods<M: mlua::UserDataMethods<BufHandle>>(methods: &mut M) {
    methods.add_method("line", |lua, this, row: Option<i64>| {
        line(lua, this.id, row)
    });
    methods.add_method(
        "set_lines",
        |lua, this, (first, last, rows): (i64, i64, LuaTable)| {
            set_lines(lua, this.id, first, last, &rows)
        },
    );
    methods.add_method("append", |lua, this, rows: LuaTable| {
        append(lua, this.id, &rows)
    });
    methods.add_method("insert", |lua, this, (pos, text): (LuaTable, String)| {
        let range = range_table(lua, &pos, &pos, "char")?;
        set_text(lua, this.id, range, text)
    });
    methods.add_method("delete", |lua, this, range: LuaTable| {
        set_text(lua, this.id, range, String::new()).map(|_| ())
    });
    methods.add_method("word_at", |lua, this, pos: Option<LuaTable>| {
        word_at(lua, this.id, pos.as_ref())
    });
    methods.add_method(
        "resolve_motion",
        |lua, this, (name, opts): (String, Option<LuaTable>)| {
            resolve_motion(lua, this.id, &name, opts.as_ref())
        },
    );
    methods.add_method(
        "resolve_textobject",
        |lua, this, (spec, opts): (String, Option<LuaTable>)| {
            resolve_textobject(lua, this.id, &spec, opts.as_ref())
        },
    );
    methods.add_method("opt", |lua, this, name: String| opt(lua, this.id, name));
    methods.add_method("set_opt", |lua, this, (name, value): (String, LuaValue)| {
        set_opt(lua, this.id, name, value)
    });
}

fn add_file_methods<M: mlua::UserDataMethods<BufHandle>>(methods: &mut M) {
    methods.add_method(
        "show",
        |lua, this, win: Option<super::windows_api::WinArg>| {
            show(lua, this.id, win.map(|win| win.0))
        },
    );
    methods.add_method(
        "save",
        |lua, this, (opts, callback): (Option<LuaTable>, Option<LuaFunction>)| {
            save(lua, this.id, opts, callback.as_ref())
        },
    );
    methods.add_method(
        "reload",
        |lua, this, (opts, callback): (Option<LuaTable>, Option<LuaFunction>)| {
            reload(lua, this.id, opts, callback.as_ref())
        },
    );
}

fn add_annotation_methods<M: mlua::UserDataMethods<BufHandle>>(methods: &mut M) {
    methods.add_method("annotate", |lua, this, opts: LuaTable| {
        annotate_api::annotate(lua, this.id, &opts)
    });
    methods.add_method("annotations", |lua, this, filter: Option<LuaTable>| {
        annotate_api::annotations(lua, this.id, filter.as_ref())
    });
    methods.add_method("unannotate", |lua, this, filter: Option<LuaTable>| {
        annotate_api::unannotate(lua, this.id, filter.as_ref())
    });
    methods.add_method(
        "update_annotation",
        |lua, this, (id, patch): (u64, LuaTable)| {
            annotate_api::update_annotation(lua, this.id, id, &patch)
        },
    );
    methods.add_method(
        "set_annotations",
        |lua, this, (ns, list): (String, LuaTable)| {
            annotate_api::set_annotations(lua, this.id, ns, &list)
        },
    );
    methods.add_method(
        "decorate",
        |lua, this, (ns, range, how, opts): (String, LuaValue, LuaValue, Option<LuaTable>)| {
            annotate_api::decorate(lua, this.id, &ns, &range, &how, opts.as_ref())
        },
    );
    methods.add_method("sign", |lua, this, _opts: LuaMultiValue| {
        unsupported(lua, this.id, "b:sign")
    });
}

#[cfg(feature = "lsp")]
fn add_lsp_methods<M: mlua::UserDataMethods<BufHandle>>(methods: &mut M) {
    methods.add_method(
        "to_lsp",
        |lua, this, (pos, client): (LuaTable, LuaValue)| to_lsp(lua, this.id, &pos, &client),
    );
    methods.add_method(
        "from_lsp",
        |lua, this, (pos, client): (LuaTable, LuaValue)| from_lsp(lua, this.id, &pos, &client),
    );
}

#[cfg(not(feature = "lsp"))]
fn add_lsp_methods<M: mlua::UserDataMethods<BufHandle>>(methods: &mut M) {
    for name in ["to_lsp", "from_lsp"] {
        methods.add_method(name, |_, _, _: LuaMultiValue| -> LuaResult<()> {
            Err(LuaError::RuntimeError("lsp feature not compiled in".into()))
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

pub(super) fn read_open<T>(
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

pub(super) fn pos_of(table: &LuaTable) -> LuaResult<(i64, i64)> {
    let row: Option<i64> = table.get("row")?;
    let col: Option<i64> = table.get("col")?;
    row.zip(col)
        .ok_or_else(|| LuaError::RuntimeError("position needs row and col".into()))
}

fn out_of_range() -> LuaError {
    LuaError::RuntimeError("position out of range".into())
}

fn row_char_col(buffer: &TextBuffer, (row, col): (i64, i64)) -> LuaResult<(usize, usize)> {
    let row0 = row
        .checked_sub(1)
        .and_then(|r| usize::try_from(r).ok())
        .filter(|&r| r < buffer.get_total_lines())
        .ok_or_else(out_of_range)?;
    let col = usize::try_from(col).map_err(|_| out_of_range())?;
    let char_col = buffer
        .byte_col_to_char_col(row0, col)
        .ok_or_else(out_of_range)?;
    Ok((row0, char_col))
}

pub(super) fn char_offset(buffer: &TextBuffer, pos: (i64, i64)) -> LuaResult<usize> {
    let (row0, char_col) = row_char_col(buffer, pos)?;
    Ok(buffer.line_col_position(row0, char_col))
}

#[cfg(feature = "lsp")]
fn line_chars(buffer: &TextBuffer, row0: usize) -> impl Iterator<Item = char> + '_ {
    let start = buffer.line_col_position(row0, 0);
    (start..start + buffer.line_text_chars(row0))
        .filter_map(|index| buffer.char_at(index))
        .map(Character::to_char_lossy)
}

#[cfg(feature = "lsp")]
fn lsp_encoding(lua: &Lua, client: &LuaValue) -> LuaResult<crate::lsp::protocol::PositionEncoding> {
    let id = super::lsp_api::client_id(client)?;
    let shared = shared_state(lua)?;
    let state = shared.borrow();
    let info = state
        .lsp_client(id)
        .ok_or_else(|| LuaError::RuntimeError(format!("unknown lsp client {id}")))?;
    Ok(crate::lsp::protocol::PositionEncoding::from_wire(info.encoding).unwrap_or_default())
}

#[cfg(feature = "lsp")]
fn to_lsp(lua: &Lua, id: u64, pos: &LuaTable, client: &LuaValue) -> LuaResult<LuaTable> {
    let encoding = lsp_encoding(lua, client)?;
    read_open(lua, id, |_, snap| {
        let buffer = &snap.buffer;
        let (row0, char_col) = row_char_col(buffer, pos_of(pos)?)?;
        let units = encoding.units_for_char_offset(line_chars(buffer, row0), char_col);
        let out = lua.create_table()?;
        out.set("line", lua_int(row0))?;
        out.set("character", lua_int(units))?;
        Ok(out)
    })
}

#[cfg(feature = "lsp")]
fn from_lsp(lua: &Lua, id: u64, pos: &LuaTable, client: &LuaValue) -> LuaResult<LuaTable> {
    let encoding = lsp_encoding(lua, client)?;
    let line: Option<i64> = pos.get("line")?;
    let character: Option<i64> = pos.get("character")?;
    let (line, character) = line
        .zip(character)
        .ok_or_else(|| LuaError::RuntimeError("position needs line and character".into()))?;
    read_open(lua, id, |_, snap| {
        let buffer = &snap.buffer;
        let row0 = usize::try_from(line)
            .ok()
            .filter(|&row| row < buffer.get_total_lines())
            .ok_or_else(out_of_range)?;
        let units = u32::try_from(character).map_err(|_| out_of_range())?;
        let char_col = encoding.char_offset_in_line(line_chars(buffer, row0), units);
        let col = buffer.char_col_to_byte_col(row0, char_col);
        pos_table(lua, (lua_int(row0 + 1), lua_int(col)))
    })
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

pub(super) fn pos_table(lua: &Lua, (row, col): (i64, i64)) -> LuaResult<LuaTable> {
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

fn queue_undo_tree(lua: &Lua, id: u64, callback: LuaFunction) -> LuaResult<()> {
    let shared = shared_state(lua)?;
    let mut state = shared.borrow_mut();
    if state.snapshot(id).is_none() {
        return Err(LuaError::RuntimeError(format!("buffer {id} is closed")));
    }
    if !state.is_active {
        return Err(LuaError::RuntimeError(
            "cannot read history: plugin generation is retired".into(),
        ));
    }
    let owner = state.current_plugin.clone();
    let callback = lua.create_registry_value(callback)?;
    state.mutations.push(PluginMutation::UndoTree {
        buf: DocumentId::new(id),
        callback,
        owner,
    });
    Ok(())
}

pub(super) fn undo_tree_table(
    lua: &Lua,
    nodes: &[crate::history::UndoNode],
) -> LuaResult<LuaTable> {
    let tree = lua.create_table_with_capacity(nodes.len(), 0)?;
    for (index, node) in nodes.iter().enumerate() {
        let entry = lua.create_table_with_capacity(0, 5)?;
        entry.raw_set("seq", lua_int(node.seq))?;
        entry.raw_set("parent", node.parent.map(lua_int))?;
        entry.raw_set("time", lua_int(node.time))?;
        entry.raw_set("current", node.current)?;
        entry.raw_set("saved", node.saved)?;
        tree.raw_set(index + 1, entry)?;
    }
    Ok(tree)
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

pub(super) fn shared_state(lua: &Lua) -> LuaResult<Rc<RefCell<LuaSharedState>>> {
    lua.app_data_ref::<Rc<RefCell<LuaSharedState>>>()
        .map(|shared| Rc::clone(&shared))
        .ok_or_else(|| LuaError::RuntimeError("plugin state unavailable".into()))
}

fn queue_open(lua: &Lua, id: u64, what: &str, mutation: PluginMutation) -> LuaResult<()> {
    let shared = shared_state(lua)?;
    let mut state = shared.borrow_mut();
    if !state.is_active {
        return Err(LuaError::RuntimeError(format!(
            "cannot {what} buffer: plugin generation is retired"
        )));
    }
    if state.snapshot(id).is_none() {
        return Err(LuaError::RuntimeError(format!("buffer {id} is closed")));
    }
    state.mutations.push(mutation);
    Ok(())
}

fn unsupported(lua: &Lua, id: u64, name: &str) -> LuaResult<()> {
    is_open(lua, id)?;
    Err(LuaError::RuntimeError(format!(
        "{name} is not supported yet"
    )))
}

fn unsupported_callback(what: &str, callback: Option<&LuaFunction>) -> LuaResult<()> {
    if callback.is_some() {
        return Err(LuaError::RuntimeError(format!(
            "{what} callbacks are not supported yet"
        )));
    }
    Ok(())
}

fn range_table(lua: &Lua, start: &LuaTable, stop: &LuaTable, kind: &str) -> LuaResult<LuaTable> {
    let range = lua.create_table()?;
    range.set("start", start.clone())?;
    range.set("stop", stop.clone())?;
    range.set("kind", kind)?;
    Ok(range)
}

fn line(lua: &Lua, id: u64, row: Option<i64>) -> LuaResult<LuaString> {
    let row = match row {
        Some(row) => row,
        None => read_open(lua, id, |_, snap| {
            Ok(char_pos(&snap.buffer, snap.buffer.cursor()).0)
        })?,
    };
    lines(lua, id, Some(row), Some(row))?.get(1)
}

fn string_rows(rows: &LuaTable) -> LuaResult<Vec<String>> {
    rows.sequence_values::<String>().collect()
}

fn set_lines(lua: &Lua, id: u64, first: i64, last: i64, rows: &LuaTable) -> LuaResult<()> {
    let rows = string_rows(rows)?;
    let count = read_open(lua, id, |_, snap| {
        Ok(lua_int(snap.buffer.get_total_lines()))
    })?;
    let from_end = |row: i64| if row < 0 { count + row + 1 } else { row };
    let (first, last) = (from_end(first), from_end(last));
    if first < 1 || last > count || first > last + 1 || (first > last && first > count) {
        return Err(LuaError::RuntimeError(format!(
            "lines {first}..{last} out of range: buffer {id} has {count} lines"
        )));
    }
    if first > last {
        if rows.is_empty() {
            return Ok(());
        }
        let at = lua.create_table()?;
        at.set("row", first)?;
        at.set("col", 0)?;
        let range = range_table(lua, &at, &at, "line")?;
        return set_text(lua, id, range, rows.join("\n") + "\n").map(|_| ());
    }
    let shared = shared_state(lua)?;
    shared
        .borrow_mut()
        .queue_buffer_change(PluginMutation::ReplaceLines {
            buf: DocumentId::new(id),
            start: lua_index(first),
            end: lua_index(last),
            lines: rows,
        });
    Ok(())
}

fn append(lua: &Lua, id: u64, rows: &LuaTable) -> LuaResult<()> {
    let rows = string_rows(rows)?;
    if rows.is_empty() {
        return Ok(());
    }
    let joined = rows.join("\n");
    let (text, end) = read_open(lua, id, |_, snap| {
        let len = snap.buffer.len();
        let terminated = len > 0 && text_of(&snap.buffer, len - 1..len) == "\n";
        let text = if len == 0 {
            joined
        } else if terminated {
            joined + "\n"
        } else {
            format!("\n{joined}")
        };
        Ok((text, char_pos(&snap.buffer, len)))
    })?;
    let at = pos_table(lua, end)?;
    let range = range_table(lua, &at, &at, "char")?;
    set_text(lua, id, range, text).map(|_| ())
}

fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn word_at(lua: &Lua, id: u64, pos: Option<&LuaTable>) -> LuaResult<LuaMultiValue> {
    read_open(lua, id, |_, snap| {
        let (row, col) = match pos {
            Some(pos) => pos_of(pos)?,
            None => char_pos(&snap.buffer, snap.buffer.cursor()),
        };
        if row < 1 || row > lua_int(snap.buffer.get_total_lines()) {
            return Err(out_of_range());
        }
        let line = super::line_bytes(&snap.buffer, lua_index(row - 1));
        let col = usize::try_from(col).map_err(|_| out_of_range())?;
        if col > line.len() {
            return Err(out_of_range());
        }
        let at = col.min(line.len().saturating_sub(1));
        if line.is_empty() || !is_word_byte(line[at]) {
            return Ok(LuaMultiValue::new());
        }
        let start = line[..at]
            .iter()
            .rposition(|&byte| !is_word_byte(byte))
            .map_or(0, |i| i + 1);
        let stop = line[at..]
            .iter()
            .position(|&byte| !is_word_byte(byte))
            .map_or(line.len(), |i| at + i);
        let range = lua.create_table()?;
        range.set("start", pos_table(lua, (row, lua_int(start)))?)?;
        range.set("stop", pos_table(lua, (row, lua_int(stop)))?)?;
        let word = lua.create_string(&line[start..stop])?;
        Ok(LuaMultiValue::from_vec(vec![
            LuaValue::String(word),
            LuaValue::Table(range),
        ]))
    })
}

fn option_scope(lua: &Lua, id: u64) -> LuaResult<(LuaTable, LuaTable)> {
    let opt: LuaTable = lua.globals().get::<LuaTable>("rift")?.get("opt")?;
    let scope = lua.create_table()?;
    scope.set("buf", lua_int(id))?;
    Ok((opt, scope))
}

fn opt(lua: &Lua, id: u64, name: String) -> LuaResult<LuaValue> {
    let (opt, scope) = option_scope(lua, id)?;
    opt.get::<LuaFunction>("get")?.call((name, scope))
}

fn set_opt(lua: &Lua, id: u64, name: String, value: LuaValue) -> LuaResult<()> {
    let (opt, scope) = option_scope(lua, id)?;
    opt.get::<LuaFunction>("set")?.call((name, value, scope))
}

fn show(lua: &Lua, id: u64, win: Option<u64>) -> LuaResult<()> {
    let shared = shared_state(lua)?;
    let mut state = shared.borrow_mut();
    if !state.is_active {
        return Err(LuaError::RuntimeError(
            "cannot show buffer: plugin generation is retired".into(),
        ));
    }
    if state.snapshot(id).is_none() {
        return Err(LuaError::RuntimeError(format!("buffer {id} is closed")));
    }
    let Some(win) = win else {
        return state.switch_buffer(id);
    };
    if !state.win_list.iter().any(|entry| entry.id == win) {
        return Err(LuaError::RuntimeError(format!("no open window {win}")));
    }
    state.mutations.push(PluginMutation::SetWindowBuffer {
        win,
        buf: DocumentId::new(id),
    });
    Ok(())
}

fn file_options(
    lua: &Lua,
    opts: Option<LuaTable>,
    what: &str,
    with_path: bool,
) -> LuaResult<(bool, Option<String>, bool)> {
    let mut force = false;
    let mut path = None;
    let mut no_hooks = false;
    if let Some(opts) = opts {
        for pair in opts.pairs::<String, LuaValue>() {
            let (key, value) = pair?;
            match key.as_str() {
                "force" => force = bool::from_lua(value, lua)?,
                "path" if with_path => path = Some(String::from_lua(value, lua)?),
                "no_hooks" if with_path => match value {
                    LuaValue::Boolean(value) => no_hooks = value,
                    other => {
                        return Err(LuaError::RuntimeError(format!(
                            "b:save option \"no_hooks\" must be a boolean, got {}",
                            other.type_name()
                        )));
                    }
                },
                other => {
                    return Err(LuaError::RuntimeError(format!(
                        "unknown {what} option \"{other}\""
                    )));
                }
            }
        }
    }
    Ok((force, path, no_hooks))
}

fn save(
    lua: &Lua,
    id: u64,
    opts: Option<LuaTable>,
    callback: Option<&LuaFunction>,
) -> LuaResult<()> {
    unsupported_callback("b:save", callback)?;
    let (force, path, no_hooks) = file_options(lua, opts, "b:save", true)?;
    queue_open(
        lua,
        id,
        "save",
        PluginMutation::SaveBuffer {
            buf: DocumentId::new(id),
            force,
            path,
            no_hooks,
        },
    )
}

fn reload(
    lua: &Lua,
    id: u64,
    opts: Option<LuaTable>,
    callback: Option<&LuaFunction>,
) -> LuaResult<()> {
    unsupported_callback("b:reload", callback)?;
    let (force, _, _) = file_options(lua, opts, "b:reload", false)?;
    queue_open(
        lua,
        id,
        "reload",
        PluginMutation::ReloadBuffer {
            buf: DocumentId::new(id),
            force,
        },
    )
}

fn resolve_options(
    api: &str,
    opts: Option<&LuaTable>,
    allowed: &[&str],
) -> LuaResult<(usize, Option<LuaTable>)> {
    let mut count = 1;
    let mut at = None;
    if let Some(opts) = opts {
        for pair in opts.pairs::<String, LuaValue>() {
            let (key, value) = pair?;
            if !allowed.contains(&key.as_str()) {
                return Err(LuaError::RuntimeError(format!(
                    "{api}: unknown option \"{key}\""
                )));
            }
            match (key.as_str(), value) {
                ("count", LuaValue::Integer(n)) if n >= 1 => {
                    count = usize::try_from(n).unwrap_or(usize::MAX).min(10_000);
                }
                ("count", _) => {
                    return Err(LuaError::RuntimeError(format!(
                        "{api}: count must be a positive integer"
                    )));
                }
                (_, LuaValue::Table(table)) => at = Some(table),
                (key, _) => {
                    return Err(LuaError::RuntimeError(format!(
                        "{api}: {key} must be a position table"
                    )));
                }
            }
        }
    }
    Ok((count, at))
}

fn resolve_motion(lua: &Lua, id: u64, name: &str, opts: Option<&LuaTable>) -> LuaResult<LuaTable> {
    use crate::action::{Action, EditorAction, Motion};
    const API: &str = "b:resolve_motion";
    let (count, from) = resolve_options(API, opts, &["count", "from"])?;
    let Action::Editor(EditorAction::Move(motion)) =
        super::parse_action(API, &format!("editor:move:{name}"))?
    else {
        return Err(LuaError::RuntimeError(format!(
            "{API}: \"{name}\" is not a motion"
        )));
    };
    if matches!(
        motion,
        Motion::PageUp | Motion::PageDown | Motion::NextMatch | Motion::PreviousMatch
    ) {
        return Err(LuaError::RuntimeError(format!(
            "{API}: motion {name} needs the display"
        )));
    }
    let mut scratch = read_open(lua, id, |_, snap| Ok(snap.buffer.clone()))?;
    let start = match &from {
        Some(pos) => char_offset(&scratch, pos_of(pos)?)?,
        None => scratch.cursor(),
    };
    crate::document::ops::standalone::place_cursor(&mut scratch, start);
    for _ in 0..count {
        if !crate::document::ops::standalone::move_cursor(&mut scratch, motion) {
            break;
        }
    }
    pos_table(lua, char_pos(&scratch, scratch.cursor()))
}

const TEXT_OBJECT_MODIFIERS: [(&str, char); 4] = [
    ("inner", 'i'),
    ("around", 'a'),
    ("inner_strict", 'I'),
    ("around_loose", 'A'),
];

const TEXT_OBJECT_KINDS: [(&str, char); 22] = [
    ("word", 'w'),
    ("bigword", 'W'),
    ("double_quote", '"'),
    ("single_quote", '\''),
    ("backtick", '`'),
    ("paren", '('),
    ("curly", 'B'),
    ("square", '['),
    ("angle", '<'),
    ("bracket", 'b'),
    ("quote", 'q'),
    ("paragraph", '{'),
    ("sentence", 's'),
    ("line", 'l'),
    ("buffer", 'g'),
    ("function_call", 'f'),
    ("argument", 'a'),
    ("function", 'F'),
    ("class", 'c'),
    ("block", 'o'),
    ("tag", 't'),
    ("number", 'd'),
];

fn text_object_notation(spec: &str) -> LuaResult<String> {
    let Some((modifier, kind)) = spec.split_once(':') else {
        return Ok(spec.to_string());
    };
    let find = |table: &[(&str, char)], name: &str, what: &str| {
        table
            .iter()
            .find(|(candidate, _)| *candidate == name)
            .map(|&(_, key)| key)
            .ok_or_else(|| {
                LuaError::RuntimeError(format!("b:resolve_textobject: unknown {what} \"{name}\""))
            })
    };
    let modifier = find(&TEXT_OBJECT_MODIFIERS, modifier, "modifier")?;
    let kind = find(&TEXT_OBJECT_KINDS, kind, "object")?;
    Ok(format!("{modifier}{kind}"))
}

fn resolve_textobject(
    lua: &Lua,
    id: u64,
    spec: &str,
    opts: Option<&LuaTable>,
) -> LuaResult<Option<LuaTable>> {
    const API: &str = "b:resolve_textobject";
    let (count, at) = resolve_options(API, opts, &["count", "pos"])?;
    let notation = text_object_notation(spec)?;
    let parsed = crate::action::table::parse_text_object(&notation)
        .ok_or_else(|| LuaError::RuntimeError(format!("{API}: unknown text object \"{spec}\"")))?;
    #[cfg(feature = "treesitter")]
    let needs_tree = crate::text_objects::requires_treesitter(parsed.kind);
    #[cfg(not(feature = "treesitter"))]
    let needs_tree = false;
    if needs_tree {
        return Err(LuaError::RuntimeError(format!(
            "{API}: \"{spec}\" is not supported yet (it needs a syntax tree)"
        )));
    }
    let mut scratch = read_open(lua, id, |_, snap| Ok(snap.buffer.clone()))?;
    let start = match &at {
        Some(pos) => char_offset(&scratch, pos_of(pos)?)?,
        None => scratch.cursor(),
    };
    crate::document::ops::standalone::place_cursor(&mut scratch, start);
    let Some(range) = crate::text_objects::resolve(parsed, &scratch, count, None) else {
        return Ok(None);
    };
    let first = range.anchor.min(range.new_cursor);
    let mut last = range.anchor.max(range.new_cursor);
    if range.inclusive {
        last = (last + 1).min(scratch.len());
    }
    let first = pos_table(lua, char_pos(&scratch, first))?;
    let last = pos_table(lua, char_pos(&scratch, last))?;
    range_table(lua, &first, &last, kind_name(range.kind)).map(Some)
}
