use std::cell::RefCell;
use std::rc::Rc;

use mlua::prelude::*;

use super::handles_api;
use super::{
    options_api, plugin_options_api, setting_value_to_lua, BufSnapshot, LuaSharedState, WinEntry,
};
use crate::document::ops::{BufferChange, BufferTarget};
use crate::plugin::lua_value::{lua_int, no_extra_args};
use crate::plugin::PluginMutation;
use crate::split::window::WindowOption;
use crate::state::UserSettings;
use crate::wrap::DisplayMap;

const REGISTRY_KEY: &str = "rift.win_handles";

pub(super) struct WinHandle {
    id: u64,
}

impl mlua::UserData for WinHandle {
    fn add_fields<F: mlua::UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("id", |_, this| Ok(lua_int(this.id)));
    }

    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method(
            "is_valid",
            |lua, this, ()| Ok(find(lua, this.id)?.is_some()),
        );
        methods.add_method("info", |lua, this, ()| info(lua, this.id));
        methods.add_method("buf", |lua, this, ()| {
            let entry = open(lua, this.id)?;
            handles_api::buf_value(lua, buf_id(&entry)?)
        });
        methods.add_method("cursor", |lua, this, ()| {
            let entry = open(lua, this.id)?;
            handles_api::cursor_at(lua, buf_id(&entry)?, entry.cursor)
        });
        methods.add_method("set_cursor", |lua, this, pos: LuaTable| {
            let entry = open(lua, this.id)?;
            let buf = buf_id(&entry)?;
            let chars = handles_api::cursor_offset(lua, buf, &pos)?;
            let shared = state_rc(lua)?;
            let mut state = shared.borrow_mut();
            if !state.is_active {
                return Err(LuaError::RuntimeError(
                    "cannot set cursor: plugin generation is retired".into(),
                ));
            }
            if state.focused_win_id == this.id {
                if let Some(snap) = state.bufs.get_mut(&buf) {
                    let (row, _) = snap.buffer.char_to_row_byte_col(chars);
                    let col = chars - snap.buffer.line_col_position(row, 0);
                    let change = BufferChange::Cursor { row, col };
                    change.apply(BufferTarget::Snapshot(
                        &mut snap.buffer,
                        snap.meta.edit_policy,
                    ));
                    snap.meta.cursor = (row, col);
                }
                state.diverged.insert(buf);
            }
            if let Some(win) = state.win_list.iter_mut().find(|win| win.id == this.id) {
                win.cursor = chars;
            }
            state.synced.win_list = None;
            state.mutations.push(PluginMutation::SetWindowCursor {
                win: this.id,
                buf: crate::document::DocumentId::new(buf),
                chars,
            });
            Ok(())
        });
        methods.add_method("scroll", |lua, this, ()| {
            let entry = open(lua, this.id)?;
            let (top, _) = visible_range(lua, this.id)?;
            Ok((top, lua_int(entry.left)))
        });
        methods.add_method(
            "set_scroll",
            |lua,
             this,
             (top, left, motion, extra): (
                i64,
                i64,
                Option<LuaTable>,
                mlua::Variadic<LuaValue>,
            )| {
                no_extra_args(&extra)?;
                let duration = motion.as_ref().map(motion_duration).transpose()?.flatten();
                set_scroll(lua, this.id, top, left, duration)
            },
        );
        methods.add_method("visible_range", |lua, this, ()| visible_range(lua, this.id));
        methods.add_method("screen_pos", |lua, this, pos: LuaTable| {
            screen_pos(lua, this.id, &pos)
        });
        add_layout_methods(methods);
        methods.add_meta_method(LuaMetaMethod::ToString, |_, this, ()| {
            Ok(format!("win:{}", this.id))
        });
    }
}

fn add_layout_methods<M: mlua::UserDataMethods<WinHandle>>(methods: &mut M) {
    methods.add_method("opt", |lua, this, name: String| {
        get_option(lua, this.id, &name)
    });
    methods.add_method("set_opt", |lua, this, (name, value): (String, LuaValue)| {
        set_option(lua, this.id, &name, Some(&value), "w:set_opt")
    });
    methods.add_method("split", |lua, this, opts: LuaTable| {
        let id = split(lua, this.id, &opts)?;
        win_value(lua, id)
    });
    methods.add_method("focus", |lua, this, extra: mlua::Variadic<LuaValue>| {
        no_extra_args(&extra)?;
        queue(lua, this.id, PluginMutation::FocusWindow { win: this.id })
    });
    methods.add_method("close", |lua, this, extra: mlua::Variadic<LuaValue>| {
        no_extra_args(&extra)?;
        queue(lua, this.id, PluginMutation::CloseWindow { win: this.id })
    });
    methods.add_method("set_buf", |lua, this, buf: handles_api::BufArg| {
        let shared = state_rc(lua)?;
        if shared.borrow().snapshot(buf.0).is_none() {
            return Err(LuaError::RuntimeError(format!("no open buffer {}", buf.0)));
        }
        queue(
            lua,
            this.id,
            PluginMutation::SetWindowBuffer {
                win: this.id,
                buf: crate::document::DocumentId::new(buf.0),
            },
        )
    });
    methods.add_method("center", |lua, this, row: Option<i64>| {
        center(lua, this.id, row)
    });
    methods.add_method(
        "move",
        |lua, this, (dir, extra): (String, mlua::Variadic<LuaValue>)| {
            no_extra_args(&extra)?;
            let direction = parse_direction(&dir)?;
            queue(
                lua,
                this.id,
                PluginMutation::MoveWindow {
                    win: Some(this.id),
                    direction,
                },
            )
        },
    );
    methods.add_method(
        "exchange",
        |lua, this, (other, extra): (Option<WinArg>, mlua::Variadic<LuaValue>)| {
            no_extra_args(&extra)?;
            let second = match other {
                Some(WinArg(id)) => id,
                None => state_rc(lua)?
                    .borrow()
                    .previous_win_id
                    .ok_or_else(|| LuaError::RuntimeError("no previous window".into()))?,
            };
            if find(lua, second)?.is_none() {
                return Err(LuaError::RuntimeError(format!("no open window {second}")));
            }
            queue(
                lua,
                this.id,
                PluginMutation::ExchangeWindows {
                    first: this.id,
                    second,
                },
            )
        },
    );
    methods.add_method(
        "resize",
        |lua,
         this,
         (opts, motion, extra): (LuaTable, Option<LuaTable>, mlua::Variadic<LuaValue>)| {
            no_extra_args(&extra)?;
            let duration = motion.as_ref().map(motion_duration).transpose()?.flatten();
            resize(lua, this.id, &opts, duration)
        },
    );
}

pub(super) struct WinArg(pub(super) u64);

impl FromLua for WinArg {
    fn from_lua(value: LuaValue, _lua: &Lua) -> LuaResult<Self> {
        match value {
            LuaValue::Integer(id) => u64::try_from(id)
                .map(Self)
                .map_err(|_| LuaError::RuntimeError(format!("no open window {id}"))),
            LuaValue::UserData(ud) => Ok(Self(ud.borrow::<WinHandle>()?.id)),
            other => Err(LuaError::RuntimeError(format!(
                "expected window handle or id, got {}",
                other.type_name()
            ))),
        }
    }
}

fn state_rc(lua: &Lua) -> LuaResult<Rc<RefCell<LuaSharedState>>> {
    lua.app_data_ref::<Rc<RefCell<LuaSharedState>>>()
        .map(|s| Rc::clone(&s))
        .ok_or_else(|| LuaError::RuntimeError("plugin state unavailable".into()))
}

fn plugin_option_target(lua: &Lua, id: u64) -> LuaResult<LuaTable> {
    let opts = lua.create_table()?;
    opts.set("scope", "win")?;
    opts.set("win", lua_int(id))?;
    Ok(opts)
}

pub(super) fn get_option(lua: &Lua, id: u64, name: &str) -> LuaResult<LuaValue> {
    let shared = state_rc(lua)?;
    if plugin_options_api::is_window_scoped(&shared, name) {
        let opts = plugin_option_target(lua, id)?;
        return Ok(
            plugin_options_api::get(lua, &shared, name, Some(&opts))?.unwrap_or(LuaValue::Nil)
        );
    }
    let entry = open(lua, id)?;
    let option = WindowOption::resolve(name).map_err(|e| LuaError::RuntimeError(e.message))?;
    let state = shared.borrow();
    let snap = window_buffer(&state, &entry)?;
    let value = option.get(&entry.options, &snap.options, &state.user_settings);
    setting_value_to_lua(lua, &value)
}

pub(super) fn set_option(
    lua: &Lua,
    id: u64,
    name: &str,
    value: Option<&LuaValue>,
    api: &str,
) -> LuaResult<()> {
    let shared = state_rc(lua)?;
    if plugin_options_api::is_window_scoped(&shared, name) {
        let opts = plugin_option_target(lua, id)?;
        return match value {
            Some(value) => plugin_options_api::set(lua, &shared, name, value, Some(&opts)),
            None => plugin_options_api::reset(lua, &shared, name, Some(&opts)),
        }
        .map(drop);
    }
    let mut entry = open(lua, id)?;
    let option = WindowOption::resolve(name).map_err(|e| LuaError::RuntimeError(e.message))?;
    let value = value
        .map(|value| options_api::scalar_value(value, api, name))
        .transpose()?;
    let mut state = shared.borrow_mut();
    if !state.is_active {
        return Err(LuaError::RuntimeError(
            "cannot change window: plugin generation is retired".into(),
        ));
    }
    let snap = window_buffer(&state, &entry)?;
    let settings = &state.user_settings;
    let old_view = entry.wrapped_view(snap, settings);
    option
        .set(&mut entry.options, value.as_deref())
        .map_err(|e| LuaError::RuntimeError(format!("{api} '{name}': {}", e.message)))?;
    let new_view = entry.wrapped_view(snap, settings);
    if old_view != new_view {
        if let Some(view) = old_view {
            entry.top = if entry.top_visual == 0 {
                0
            } else {
                let mut map = entry.map_for_view(snap, view);
                map.extend_to_row(&snap.buffer, entry.top_visual.saturating_add(1));
                map.get_visual_row(entry.top_visual)
                    .map_or(entry.top, |row| row.logical_line)
            };
        }
        entry.top_visual = entry.visual_top(snap, settings, entry.top);
        if new_view.is_some() {
            entry.left = 0;
        }
    }
    if let Some(win) = state.win_list.iter_mut().find(|win| win.id == id) {
        *win = entry;
    }
    state.synced.win_list = None;
    state.mutations.push(PluginMutation::SetWindowOption {
        win: id,
        name: option.name().to_owned(),
        value,
    });
    Ok(())
}

fn window_buffer<'state>(
    state: &'state LuaSharedState,
    entry: &WinEntry,
) -> LuaResult<&'state BufSnapshot> {
    let buf = buf_id(entry)?;
    state
        .snapshot(buf)
        .ok_or_else(|| state.missing(buf, format!("buffer {buf} is closed")))
}

impl WinEntry {
    fn gutter(&self, snap: &BufSnapshot) -> usize {
        crate::state::State::doc_gutter_cols(
            self.options.shows_numbers(&snap.options),
            snap.buffer.last_real_line() + 1,
        )
    }

    fn wrapped_view(&self, snap: &BufSnapshot, settings: &UserSettings) -> Option<(usize, bool)> {
        if !self.wrap_supported {
            return None;
        }
        let width = snap.options.view_wrap_width(
            self.options.wrap.as_ref(),
            self.visible_cols.saturating_sub(self.gutter(snap)).max(1),
            settings.soft_wrap(),
            settings.wrap_width(),
        )?;
        Some((width, self.options.lsp_virtual_text(settings)))
    }

    fn display_map(&self, snap: &BufSnapshot, settings: &UserSettings) -> Option<DisplayMap> {
        self.wrapped_view(snap, settings)
            .map(|view| self.map_for_view(snap, view))
    }

    fn map_for_view(&self, snap: &BufSnapshot, (width, include_lsp): (usize, bool)) -> DisplayMap {
        let eol_rows = if include_lsp {
            &self.eol_rows
        } else {
            &self.non_lsp_eol_rows
        };
        DisplayMap::empty(width, snap.options.tab_width()).with_eol_rows(eol_rows.to_vec())
    }

    fn visual_top(&self, snap: &BufSnapshot, settings: &UserSettings, top: usize) -> usize {
        if top == 0 {
            return 0;
        }
        self.display_map(snap, settings).map_or(top, |mut map| {
            map.extend_to_char(&snap.buffer, snap.buffer.line_col_position(top, 0));
            map.logical_to_first_visual(top)
        })
    }
}

fn queue(lua: &Lua, id: u64, mutation: PluginMutation) -> LuaResult<()> {
    open(lua, id)?;
    let shared = state_rc(lua)?;
    let mut state = shared.borrow_mut();
    if !state.is_active {
        return Err(LuaError::RuntimeError(
            "cannot change window: plugin generation is retired".into(),
        ));
    }
    state.mutations.push(mutation);
    Ok(())
}

fn center(lua: &Lua, id: u64, row: Option<i64>) -> LuaResult<()> {
    let entry = open(lua, id)?;
    let buf = buf_id(&entry)?;
    let top = {
        let shared = state_rc(lua)?;
        let state = shared.borrow();
        let snap = state
            .snapshot(buf)
            .ok_or_else(|| LuaError::RuntimeError(format!("buffer {buf} is closed")))?;
        let total = snap.buffer.get_total_lines();
        let row0 = match row {
            Some(row) => usize::try_from(row)
                .ok()
                .and_then(|r| r.checked_sub(1))
                .filter(|&r| r < total)
                .ok_or_else(|| LuaError::RuntimeError("position out of range".into()))?,
            None => {
                snap.buffer
                    .char_to_row_byte_col(entry.cursor.min(snap.buffer.len()))
                    .0
            }
        };
        let content_rows = entry.visible_rows.saturating_sub(1);
        let max_top = total.saturating_sub(content_rows);
        row0.saturating_sub(content_rows / 2).min(max_top)
    };
    set_scroll(lua, id, lua_int(top) + 1, lua_int(entry.left), None)
}

fn parse_direction(name: &str) -> LuaResult<crate::split::navigation::Direction> {
    use crate::split::navigation::Direction;
    match name {
        "left" => Ok(Direction::Left),
        "right" => Ok(Direction::Right),
        "up" => Ok(Direction::Up),
        "down" => Ok(Direction::Down),
        _ => Err(LuaError::RuntimeError(format!("unknown direction: {name}"))),
    }
}

/// Longest animation a plugin may ask for, matching the duration options.
const MAX_MOTION_MS: i64 = 1000;

/// `{ duration = ms }`: how long this change animates.
fn motion_duration(opts: &LuaTable) -> LuaResult<Option<u64>> {
    for pair in opts.pairs::<String, LuaValue>() {
        let (key, _) = pair?;
        if key != "duration" {
            return Err(LuaError::RuntimeError(format!(
                "unknown motion option \"{key}\""
            )));
        }
    }
    opts.get::<Option<i64>>("duration")?
        .map(|ms| {
            u64::try_from(ms)
                .ok()
                .filter(|_| ms <= MAX_MOTION_MS)
                .ok_or_else(|| {
                    LuaError::RuntimeError(format!("duration must be 0 to {MAX_MOTION_MS} ms"))
                })
        })
        .transpose()
}

fn resize(lua: &Lua, id: u64, opts: &LuaTable, duration: Option<u64>) -> LuaResult<()> {
    use crate::split::tree::SplitDirection;
    for pair in opts.pairs::<String, LuaValue>() {
        let (key, _) = pair?;
        if key != "width" && key != "height" {
            return Err(LuaError::RuntimeError(format!(
                "unknown resize option \"{key}\""
            )));
        }
    }
    let width: Option<i64> = opts.get("width")?;
    let height: Option<i64> = opts.get("height")?;
    if width.is_none() && height.is_none() {
        return Err(LuaError::RuntimeError(
            "w:resize needs width or height".into(),
        ));
    }
    let entry = open(lua, id)?;
    for (target, current, direction) in [
        (width, entry.cols, SplitDirection::Vertical),
        (height, entry.rows, SplitDirection::Horizontal),
    ] {
        let Some(target) = target else {
            continue;
        };
        if target < 1 {
            return Err(LuaError::RuntimeError("size out of range".into()));
        }
        let delta = i32::try_from(target - lua_int(current))
            .map_err(|_| LuaError::RuntimeError("size out of range".into()))?;
        if delta != 0 {
            queue(
                lua,
                id,
                PluginMutation::ResizeWindow {
                    win: id,
                    direction,
                    delta,
                    duration,
                },
            )?;
        }
    }
    Ok(())
}

fn split(lua: &Lua, id: u64, opts: &LuaTable) -> LuaResult<u64> {
    for pair in opts.pairs::<String, LuaValue>() {
        let (key, _) = pair?;
        if !matches!(key.as_str(), "dir" | "buf" | "size" | "focus") {
            return Err(LuaError::RuntimeError(format!(
                "unknown split option \"{key}\""
            )));
        }
    }
    let dir: String = opts
        .get::<Option<String>>("dir")?
        .ok_or_else(|| LuaError::RuntimeError("w:split needs dir".into()))?;
    let direction = parse_direction(&dir)?;
    let buf = opts
        .get::<Option<handles_api::BufArg>>("buf")?
        .map(|buf| buf.0);
    let size = match opts.get::<Option<i64>>("size")? {
        Some(size) => Some(
            usize::try_from(size)
                .ok()
                .filter(|&size| size >= 1)
                .ok_or_else(|| LuaError::RuntimeError("size out of range".into()))?,
        ),
        None => None,
    };
    let focus = opts.get::<Option<bool>>("focus")?.unwrap_or(false);
    let entry = open(lua, id)?;
    let shared = state_rc(lua)?;
    let mut state = shared.borrow_mut();
    if let Some(buf) = buf {
        if state.snapshot(buf).is_none() {
            return Err(LuaError::RuntimeError(format!("no open buffer {buf}")));
        }
    }
    if !state.is_active {
        return Err(LuaError::RuntimeError(
            "cannot change window: plugin generation is retired".into(),
        ));
    }
    let new = state.win_ids.pop().ok_or_else(|| {
        LuaError::RuntimeError("creation quota exceeded; continue from rift.schedule".into())
    })?;
    let mut provisional = entry.clone();
    provisional.id = new;
    provisional.options = crate::split::window::WindowOptions::default();
    if let Some(buf) = buf {
        provisional.buf = usize::try_from(buf).map_err(LuaError::external)?;
    }
    provisional.top = 0;
    provisional.left = 0;
    provisional.top_visual = 0;
    state.win_list.push(provisional);
    state.synced.win_list = None;
    state.mutations.push(PluginMutation::SplitWindow {
        win: new,
        target: id,
        direction,
        buf: buf.map(crate::document::DocumentId::new),
        size,
        focus,
    });
    Ok(new)
}
fn find(lua: &Lua, id: u64) -> LuaResult<Option<WinEntry>> {
    let state = state_rc(lua)?;
    let state = state.borrow();
    Ok(state.win_list.iter().find(|w| w.id == id).cloned())
}

fn open(lua: &Lua, id: u64) -> LuaResult<WinEntry> {
    if let Some(entry) = find(lua, id)? {
        return Ok(entry);
    }
    let failure = state_rc(lua)?.borrow().win_failures.get(&id).cloned();
    Err(LuaError::RuntimeError(match failure {
        Some(reason) => format!("creation failed: {reason}"),
        None => format!("window {id} is closed"),
    }))
}

fn buf_id(entry: &WinEntry) -> LuaResult<u64> {
    u64::try_from(entry.buf).map_err(LuaError::external)
}

fn info(lua: &Lua, id: u64) -> LuaResult<LuaTable> {
    let entry = open(lua, id)?;
    let focused = state_rc(lua)?.borrow().focused_win_id;
    let t = lua.create_table()?;
    t.set("id", lua_int(id))?;
    t.set("buf", handles_api::buf_value(lua, buf_id(&entry)?)?)?;
    t.set("row", lua_int(entry.row))?;
    t.set("col", lua_int(entry.col))?;
    t.set("top", visible_range(lua, id)?.0)?;
    t.set("left", lua_int(entry.left))?;
    t.set("height", lua_int(entry.rows))?;
    t.set("width", lua_int(entry.cols))?;
    t.set("current", entry.id == focused)?;
    Ok(t)
}

fn set_scroll(lua: &Lua, id: u64, top: i64, left: i64, duration: Option<u64>) -> LuaResult<()> {
    let entry = open(lua, id)?;
    let shared = state_rc(lua)?;
    let mut state = shared.borrow_mut();
    let snap = window_buffer(&state, &entry)?;
    let total = snap.buffer.get_total_lines();
    let out_of_range = || LuaError::RuntimeError("scroll out of range".into());
    let top = usize::try_from(top)
        .ok()
        .and_then(|t| t.checked_sub(1))
        .filter(|&t| t < total)
        .ok_or_else(out_of_range)?;
    let left = usize::try_from(left).map_err(|_| out_of_range())?;
    let top_visual = entry.visual_top(snap, &state.user_settings, top);
    if !state.is_active {
        return Err(LuaError::RuntimeError(
            "cannot set scroll: plugin generation is retired".to_string(),
        ));
    }
    if let Some(win) = state.win_list.iter_mut().find(|w| w.id == id) {
        win.top = top;
        win.left = left;
        win.top_visual = top_visual;
    }
    if state.focused_win_id == id {
        state.scroll = (top, left);
    }
    state.synced.win_list = None;
    state.mutations.push(PluginMutation::SetWindowScroll {
        win: id,
        top,
        top_visual,
        left,
        duration,
    });
    Ok(())
}

fn visible_range(lua: &Lua, id: u64) -> LuaResult<(i64, i64)> {
    let entry = open(lua, id)?;
    let shared = state_rc(lua)?;
    let state = shared.borrow();
    let snap = window_buffer(&state, &entry)?;
    let rows = entry.visible_rows.saturating_sub(1);
    if let Some(mut map) = entry.display_map(snap, &state.user_settings) {
        map.extend_to_row(&snap.buffer, entry.top_visual.saturating_add(rows.max(1)));
        let first = map
            .get_visual_row(entry.top_visual)
            .map_or(0, |row| row.logical_line);
        let last = map
            .get_visual_row(entry.top_visual.saturating_add(rows.saturating_sub(1)))
            .map_or_else(
                || snap.buffer.get_total_lines().saturating_sub(1),
                |row| row.logical_line,
            );
        Ok((lua_int(first) + 1, lua_int(last) + 1))
    } else {
        let last = snap
            .buffer
            .get_total_lines()
            .min(entry.top.saturating_add(rows));
        Ok((lua_int(entry.top) + 1, lua_int(last)))
    }
}

fn screen_pos(lua: &Lua, id: u64, pos: &LuaTable) -> LuaResult<Option<LuaTable>> {
    let entry = open(lua, id)?;
    let buf = buf_id(&entry)?;
    let chars = handles_api::cursor_offset(lua, buf, pos)?;
    let shared = state_rc(lua)?;
    let state = shared.borrow();
    let snap = window_buffer(&state, &entry)?;
    let buffer = &snap.buffer;
    let (line, _) = buffer.char_to_row_byte_col(chars);
    let line_start = buffer.line_col_position(line, 0);
    let start_byte = buffer.char_to_byte(line_start);
    let cursor_byte = buffer.char_to_byte(chars);
    let leading: usize = entry
        .leading
        .iter()
        .filter(|(offset, _)| *offset >= start_byte && *offset <= cursor_byte)
        .map(|(_, width)| *width)
        .sum();
    let (visual_row, visual_col, top) =
        if let Some(mut map) = entry.display_map(snap, &state.user_settings) {
            map.extend_to_char(buffer, chars);
            (
                map.char_to_visual_row(chars),
                map.char_to_visual_col(chars, buffer) + leading,
                entry.top_visual,
            )
        } else {
            (
                line,
                crate::render::calculate_cursor_column_at(
                    buffer,
                    line,
                    snap.options.tab_width(),
                    chars,
                ) + leading,
                entry.top,
            )
        };
    let Some(row) = visual_row.checked_sub(top) else {
        return Ok(None);
    };
    let Some(col) = visual_col.checked_sub(entry.left) else {
        return Ok(None);
    };
    let col = col.saturating_add(entry.gutter(snap));
    if row >= entry.visible_rows.saturating_sub(1) || col >= entry.visible_cols {
        return Ok(None);
    }
    let result = lua.create_table()?;
    result.set("row", lua_int(entry.row.saturating_add(row)) + 1)?;
    result.set("col", lua_int(entry.col.saturating_add(col)))?;
    Ok(Some(result))
}

pub(in crate::plugin) fn win_value(lua: &Lua, id: u64) -> LuaResult<LuaAnyUserData> {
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
    let ud = lua.create_userdata(WinHandle { id })?;
    cache.raw_set(key, ud.clone())?;
    Ok(ud)
}

fn layout_node(lua: &Lua, node: &crate::split::tree::SplitNode) -> LuaResult<LuaTable> {
    use crate::split::tree::{SplitDirection, SplitNode};

    let table = lua.create_table()?;
    match node {
        SplitNode::Leaf(id) => table.set("win", win_value(lua, id.get())?)?,
        SplitNode::Split {
            direction,
            ratio,
            first,
            second,
        } => {
            let direction = match direction {
                SplitDirection::Horizontal => "horizontal",
                SplitDirection::Vertical => "vertical",
            };
            table.set("direction", direction)?;
            table.set("ratio", *ratio)?;
            table.set("first", layout_node(lua, first)?)?;
            table.set("second", layout_node(lua, second)?)?;
        }
    }
    Ok(table)
}

pub(super) fn register(
    lua: &Lua,
    api: &LuaTable,
    shared: &Rc<RefCell<LuaSharedState>>,
) -> LuaResult<()> {
    let sh = Rc::clone(shared);
    let win_fn = lua.create_function(move |lua, (_, id): (LuaValue, Option<WinArg>)| {
        let id = match id {
            Some(WinArg(id)) => id,
            None => sh.borrow().focused_win_id,
        };
        if find(lua, id)?.is_none() {
            return Err(LuaError::RuntimeError(format!("no open window {id}")));
        }
        win_value(lua, id)
    })?;
    let meta = lua.create_table()?;
    meta.set("__call", win_fn)?;

    let list_sh = Rc::clone(shared);
    let list = lua.create_function(move |lua, ()| {
        let ids: Vec<u64> = list_sh.borrow().win_list.iter().map(|w| w.id).collect();
        let result = lua.create_table()?;
        for (i, id) in ids.into_iter().enumerate() {
            result.set(i + 1, win_value(lua, id)?)?;
        }
        Ok(result)
    })?;

    let layout_sh = Rc::clone(shared);
    let layout = lua.create_function(move |lua, ()| {
        let state = layout_sh.borrow();
        let root = state
            .win_layout
            .as_ref()
            .ok_or_else(|| LuaError::RuntimeError("window layout is unavailable".to_string()))?;
        layout_node(lua, root)
    })?;

    let prev_sh = Rc::clone(shared);
    let previous = lua.create_function(move |lua, ()| {
        let prev = prev_sh.borrow().previous_win_id;
        if let Some(id) = prev {
            if find(lua, id)?.is_some() {
                return Ok(LuaValue::UserData(win_value(lua, id)?));
            }
        }
        Ok(LuaValue::Nil)
    })?;
    let nav_sh = Rc::clone(shared);
    let navigate =
        lua.create_function(move |_, (dir, extra): (String, mlua::Variadic<LuaValue>)| {
            no_extra_args(&extra)?;
            let direction = parse_direction(&dir)?;
            nav_sh
                .borrow_mut()
                .mutations
                .push(PluginMutation::ExecAction(crate::action::Action::Editor(
                    crate::action::EditorAction::SplitWindow {
                        direction: crate::split::tree::SplitDirection::Horizontal,
                        subcommand: crate::command_line::commands::types::SplitSubcommand::Navigate(
                            direction,
                        ),
                    },
                )));
            Ok(())
        })?;
    let equalize_sh = Rc::clone(shared);
    let equalize = lua.create_function(move |_, ()| {
        equalize_sh
            .borrow_mut()
            .mutations
            .push(PluginMutation::ExecAction(crate::action::Action::Editor(
                crate::action::EditorAction::SplitWindow {
                    direction: crate::split::tree::SplitDirection::Vertical,
                    subcommand: crate::command_line::commands::types::SplitSubcommand::Equalize,
                },
            )));
        Ok(())
    })?;

    let win = lua.create_table()?;
    win.set("list", list)?;
    win.set("layout", layout)?;
    win.set("navigate", navigate)?;
    win.set("equalize", equalize)?;
    win.set("previous", previous)?;
    win.set_metatable(Some(meta))?;
    api.set("win", win)?;
    Ok(())
}
