use super::{
    line_bytes, opts_target, parse_action, registered_commands, setting_value_to_lua, LuaHost,
    LuaSharedState,
};
use crate::action::{Action, EditorAction};
use crate::document::DocumentId;
use crate::floating_window::popup::PopupContent;
use crate::plugin::lua_value::{lua_index, lua_int};
use crate::plugin::PluginMutation;
use mlua::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

impl LuaHost {
    pub(super) fn resource_owner(
        lua: &Lua,
        shared: &RefCell<LuaSharedState>,
        registry: &str,
        key: &str,
    ) -> LuaResult<Option<String>> {
        let owner = shared.borrow().current_plugin.clone();
        let entries: LuaTable = lua.globals().get(registry)?;
        let entry = lua.create_table()?;
        entry.set("plugin", owner.as_deref())?;
        entries.set(key, entry)?;
        Ok(owner)
    }

    pub(super) fn register_float(
        lua: &Lua,
        api: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        {
            let sh = Rc::clone(shared);
            let f =
                lua.create_function(move |_, (lines, opts): (LuaTable, Option<LuaTable>)| {
                    let mut v = Vec::new();
                    for s in lines.sequence_values::<String>() {
                        v.push(s?);
                    }
                    let buf = opts_target(&sh, opts.as_ref())?;
                    let mut s = sh.borrow_mut();
                    s.queue_buffer_change(PluginMutation::AppendLines {
                        buf: DocumentId::new(buf),
                        lines: v,
                    });
                    Ok(())
                })?;
            api.set("append_lines", f)?;
        }

        // rift.open_float(title, lines)
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, (title, lines): (String, LuaTable)| {
                let mut v = Vec::new();
                for s in lines.sequence_values::<String>() {
                    v.push(s?);
                }
                sh.borrow_mut()
                    .mutations
                    .push(PluginMutation::OpenFloat(PopupContent::new(title, v)));
                Ok(())
            })?;
            api.set("open_float", f)?;
        }

        // rift.close_float()
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, ()| {
                sh.borrow_mut().mutations.push(PluginMutation::CloseFloat);
                Ok(())
            })?;
            api.set("close_float", f)?;
        }

        Ok(())
    }

    pub(super) fn register_cursor_lines(
        lua: &Lua,
        api: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |lua, ()| {
                let id = u64::try_from(sh.borrow().buf_id).map_err(LuaError::external)?;
                super::handles_api::buf_value(lua, id)
            })?;
            api.set("current_buf", f)?;
        }

        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, opts: Option<LuaTable>| {
                let buf = opts_target(&sh, opts.as_ref())?;
                let s = sh.borrow();
                let (row, col) = s.snapshot(buf).map_or((0, 0), |snap| {
                    let (row, char_col) = snap.meta.cursor;
                    (row, snap.buffer.char_col_to_byte_col(row, char_col))
                });
                Ok((lua_int(row) + 1, lua_int(col)))
            })?;
            api.set("get_cursor", f)?;
        }

        // start/end are 1-indexed; end = -1 means last line
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(
                move |lua, (start, end_, opts): (LuaValue, Option<i64>, Option<LuaTable>)| {
                    let (start, end_, opts) = match start {
                        LuaValue::Table(opts) if end_.is_none() => (1, -1, Some(opts)),
                        LuaValue::Nil => (1, end_.unwrap_or(-1), opts),
                        value => (i64::from_lua(value, lua)?, end_.unwrap_or(-1), opts),
                    };
                    let buf = opts_target(&sh, opts.as_ref())?;
                    let s = sh.borrow();
                    let t = lua.create_table()?;
                    let Some(buffer) = s.snapshot(buf).map(|snap| &snap.buffer) else {
                        return Ok(t);
                    };
                    let count = buffer.get_total_lines();
                    let len = lua_int(count);
                    let start = lua_index(start.saturating_sub(1)).min(count);
                    let end_ = lua_index(if end_ < 0 {
                        len + end_ + 1
                    } else {
                        end_.min(len)
                    });
                    for (i, row) in (start..end_).enumerate() {
                        t.set(i + 1, lua.create_string(line_bytes(buffer, row))?)?;
                    }
                    Ok(t)
                },
            )?;
            api.set("get_lines", f)?;
        }

        Ok(())
    }

    pub(super) fn register_commands(
        lua: &Lua,
        api: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        // rift.register_command(name, fn [, description [, arg_type]])
        // arg_type drives argument completion: "file", "dir"
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(
                move |lua,
                      (name, callback, desc, arg_type): (
                    String,
                    LuaFunction,
                    Option<String>,
                    Option<String>,
                )| {
                    let plugin_name = sh.borrow_mut().current_plugin.clone();
                    let cmds: LuaTable = lua.globals().get("_rift_commands")?;
                    let entry = lua.create_table()?;
                    entry.set("fn", callback)?;
                    entry.set("description", desc.unwrap_or_default())?;
                    if let Some(at) = arg_type {
                        entry.set("arg_type", at)?;
                    }
                    if let Some(name_str) = plugin_name {
                        entry.set("plugin", name_str)?;
                    }
                    cmds.set(name, entry)?;
                    Ok(())
                },
            )?;
            api.set("register_command", f)?;
        }
        lua.globals().set("_rift_commands", lua.create_table()?)?;

        // rift.register_action(id, fn)  - register a keymap action handler
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |lua, (id, callback): (String, LuaFunction)| {
                let plugin_name = sh.borrow_mut().current_plugin.clone();
                let actions: LuaTable = lua.globals().get("_rift_actions")?;
                let entry = lua.create_table()?;
                entry.set("fn", callback)?;
                if let Some(name) = plugin_name {
                    entry.set("plugin", name)?;
                }
                actions.set(id, entry)?;
                Ok(())
            })?;
            api.set("register_action", f)?;
        }
        lua.globals().set("_rift_actions", lua.create_table()?)?;

        Ok(())
    }

    pub(super) fn register_emit(
        lua: &Lua,
        api: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        // rift.emit(event_name [, payload])  - fire a UserEvent to all registered handlers
        // Optional payload table keys are merged into the event table alongside `name`.
        {
            let sh = Rc::clone(shared);
            let f =
                lua.create_function(move |lua, (name, payload): (String, Option<LuaTable>)| {
                    let handlers: LuaTable = lua.globals().get("_rift_handlers")?;
                    let list: Option<LuaTable> = handlers.get("UserEvent")?;
                    if let Some(list) = list {
                        let ev = lua.create_table()?;
                        ev.set("name", name.as_str())?;
                        if let Some(p) = payload {
                            for pair in p.pairs::<LuaValue, LuaValue>() {
                                let (k, v) = pair?;
                                ev.set(k, v)?;
                            }
                        }
                        // Snapshot the handler list before dispatch so handlers that
                        // call rift.on/rift.off mid-pass only affect the next emit.
                        let snapshot: Vec<LuaTable> = list
                            .sequence_values::<LuaTable>()
                            .collect::<LuaResult<_>>()?;
                        for entry in snapshot {
                            let plugin = Self::entry_plugin(&entry);
                            if sh.borrow().plugin_disabled(plugin.as_deref()) {
                                continue;
                            }
                            let f: LuaFunction = entry.get("fn")?;
                            let previous =
                                std::mem::replace(&mut sh.borrow_mut().current_plugin, plugin);
                            let result = f.call::<()>(ev.clone());
                            sh.borrow_mut().current_plugin = previous;
                            result?;
                        }
                    }
                    Ok(())
                })?;
            api.set("emit", f)?;
        }

        Ok(())
    }

    pub(super) fn register_options(
        lua: &Lua,
        api: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        let resolver = crate::command_line::settings::resolver::SettingsResolver::new(
            crate::document::definitions::create_document_settings_registry(),
            crate::state::definitions::create_settings_registry(),
        );
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(
                move |_, (name, value, opts): (String, LuaValue, Option<LuaTable>)| {
                    let value_str = match &value {
                        LuaValue::Boolean(b) => b.to_string(),
                        LuaValue::Integer(n) => n.to_string(),
                        LuaValue::Number(n) => crate::num::f64_to_i64(*n).to_string(),
                        LuaValue::String(s) => s.to_str()?.to_string(),
                        _ => return Ok(()),
                    };
                    let buf = opts_target(&sh, opts.as_ref())?;
                    let mut guard = sh.borrow_mut();
                    let s = &mut *guard;
                    let local = resolver.is_local(&name);
                    let mut scratch = crate::document::definitions::DocumentOptions::default();
                    let options = s
                        .bufs
                        .get_mut(&buf)
                        .map_or(&mut scratch, |snap| &mut snap.options);
                    let _ = resolver.set(&name, Some(&value_str), options, &mut s.user_settings);
                    if local {
                        s.diverged.insert(buf);
                    } else {
                        s.synced.user_settings = None;
                    }
                    let buf = local.then(|| DocumentId::new(buf));
                    s.mutations.push(PluginMutation::SetOption {
                        buf,
                        name,
                        value: value_str,
                    });
                    Ok(())
                },
            )?;
            api.set("set_option", f)?;
        }

        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |lua, (name, opts): (String, Option<LuaTable>)| {
                let buf = opts_target(&sh, opts.as_ref())?;
                let s = sh.borrow();
                let default_options;
                let options = if let Some(snap) = s.snapshot(buf) {
                    &snap.options
                } else {
                    default_options = crate::document::definitions::DocumentOptions::default();
                    &default_options
                };
                resolver.get(&name, options, &s.user_settings).map_or_else(
                    || Ok(LuaValue::Nil),
                    |value| setting_value_to_lua(lua, &value),
                )
            })?;
            api.set("get_option", f)?;
        }

        Ok(())
    }

    pub(super) fn register_action_list(lua: &Lua, api: &LuaTable) -> LuaResult<()> {
        let f = lua.create_function(|lua, ()| {
            let result = lua.create_table()?;
            for spec in crate::action::table::ACTIONS {
                let entry = lua.create_table()?;
                entry.set("id", spec.id)?;
                entry.set(
                    "args",
                    lua.create_sequence_from(spec.args.iter().map(|arg| arg.name()))?,
                )?;
                entry.set("operation", spec.op)?;
                entry.set("description", spec.doc)?;
                result.push(entry)?;
            }
            for (kind, actions) in crate::action::table::KIND_ACTIONS {
                for spec in *actions {
                    let entry = lua.create_table()?;
                    entry.set("id", spec.id)?;
                    entry.set("args", lua.create_table()?)?;
                    entry.set("kind", *kind)?;
                    entry.set("operation", spec.op)?;
                    entry.set("description", spec.doc)?;
                    result.push(entry)?;
                }
            }
            Ok(result)
        })?;
        api.set("get_actions", f)
    }

    pub(super) fn register_editor_state(
        lua: &Lua,
        api: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        // rift.get_commands() -> sequence of { name, description }
        {
            let f = lua.create_function(|lua, ()| {
                let result = lua.create_table()?;
                for (i, (name, desc, _)) in registered_commands(lua).into_iter().enumerate() {
                    let entry = lua.create_table()?;
                    entry.set("name", name)?;
                    entry.set("description", desc)?;
                    result.set(i + 1, entry)?;
                }
                Ok(result)
            })?;
            api.set("get_commands", f)?;
        }

        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, opts: Option<LuaTable>| {
                let buf = opts_target(&sh, opts.as_ref())?;
                sh.borrow_mut().mutations.push(PluginMutation::SaveBuffer {
                    buf: DocumentId::new(buf),
                    force: false,
                    path: None,
                });
                Ok(())
            })?;
            api.set("save", f)?;
        }

        // rift.get_tab_width() -> integer
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, ()| {
                let s = sh.borrow();
                Ok(lua_int(s.snapshot(s.current_id()).map_or(
                    crate::document::definitions::DocumentOptions::default().tab_width(),
                    |snap| snap.options.tab_width(),
                )))
            })?;
            api.set("get_tab_width", f)?;
        }

        // rift.get_expand_tabs() -> boolean
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, ()| {
                let s = sh.borrow();
                Ok(s.snapshot(s.current_id()).map_or(
                    crate::document::definitions::DocumentOptions::default().expand_tabs(),
                    |snap| snap.options.expand_tabs(),
                ))
            })?;
            api.set("get_expand_tabs", f)?;
        }

        register_mode(lua, api, shared)?;

        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, opts: Option<LuaTable>| {
                let buf = opts_target(&sh, opts.as_ref())?;
                let s = sh.borrow();
                Ok(lua_int(
                    s.snapshot(buf)
                        .map_or(0, |snap| snap.buffer.get_total_lines()),
                ))
            })?;
            api.set("get_line_count", f)?;
        }

        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, opts: Option<LuaTable>| {
                let buf = opts_target(&sh, opts.as_ref())?;
                Ok(sh
                    .borrow()
                    .snapshot(buf)
                    .is_some_and(|snap| snap.meta.history.can_undo))
            })?;
            api.set("can_undo", f)?;
        }

        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, opts: Option<LuaTable>| {
                let buf = opts_target(&sh, opts.as_ref())?;
                Ok(sh
                    .borrow()
                    .snapshot(buf)
                    .is_some_and(|snap| snap.meta.history.can_redo))
            })?;
            api.set("can_redo", f)?;
        }

        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, opts: Option<LuaTable>| {
                let buf = opts_target(&sh, opts.as_ref())?;
                Ok(sh
                    .borrow()
                    .snapshot(buf)
                    .is_some_and(|snap| snap.meta.is_dirty))
            })?;
            api.set("is_dirty", f)?;
        }

        Ok(())
    }

    pub(super) fn register_scroll(
        lua: &Lua,
        api: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        // rift.get_scroll() -> top_line, left_col
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, ()| {
                let s = sh.borrow_mut();
                Ok((lua_int(s.scroll.0), lua_int(s.scroll.1)))
            })?;
            api.set("get_scroll", f)?;
        }

        // rift.set_scroll(top_line, left_col)
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, (top, left): (usize, usize)| {
                let mut s = sh.borrow_mut();
                s.scroll = (top, left);
                s.mutations.push(PluginMutation::SetScroll(top, left));
                Ok(())
            })?;
            api.set("set_scroll", f)?;
        }

        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, opts: Option<LuaTable>| {
                let buf = opts_target(&sh, opts.as_ref())?;
                Ok(sh
                    .borrow()
                    .snapshot(buf)
                    .map_or("lf", |snap| snap.options.line_ending().name()))
            })?;
            api.set("get_line_ending", f)?;
        }

        // rift.set_line_ending(type) - "lf" | "crlf"
        {
            let sh = Rc::clone(shared);
            let f =
                lua.create_function(move |_, (ending, opts): (String, Option<LuaTable>)| {
                    let buf = opts_target(&sh, opts.as_ref())?;
                    let mut s = sh.borrow_mut();
                    s.edit_local_snapshot(buf, |snap| {
                        let ending = crate::document::LineEnding::from_name(&ending).name();
                        let _ = crate::document::definitions::create_document_settings_registry()
                            .set("line_ending", Some(ending), &mut snap.options);
                    });
                    s.mutations.push(PluginMutation::SetLineEnding {
                        buf: DocumentId::new(buf),
                        ending,
                    });
                    Ok(())
                })?;
            api.set("set_line_ending", f)?;
        }

        Ok(())
    }

    pub(super) fn register_search(
        lua: &Lua,
        api: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        // rift.search(needle [, opts]) -> array of {row, col_start, col_end}
        // Literal search, 1-indexed rows/0-indexed cols; opts.whole_word restricts to word boundaries.
        {
            let sh = Rc::clone(shared);
            let f =
                lua.create_function(move |lua, (needle, opts): (String, Option<LuaTable>)| {
                    let whole_word = opts
                        .as_ref()
                        .and_then(|t| t.get::<bool>("whole_word").ok())
                        .unwrap_or(false);
                    let buf = opts_target(&sh, opts.as_ref())?;
                    let s = sh.borrow();
                    let results = lua.create_table()?;
                    let Some(buffer) = s.snapshot(buf).map(|snap| &snap.buffer) else {
                        return Ok(results);
                    };
                    let needle = needle.as_bytes();
                    if needle.is_empty() {
                        return Ok(results);
                    }
                    for row_idx in 0..buffer.get_total_lines() {
                        let bytes = line_bytes(buffer, row_idx);
                        let mut start = 0;
                        while let Some(pos) = bytes
                            .get(start..)
                            .and_then(|rest| rest.windows(needle.len()).position(|w| w == needle))
                        {
                            let col_start = start + pos;
                            let col_end = col_start + needle.len();
                            if whole_word {
                                let before_ok = col_start == 0
                                    || !bytes[col_start - 1].is_ascii_alphanumeric()
                                        && bytes[col_start - 1] != b'_';
                                let after_ok = col_end >= bytes.len()
                                    || !bytes[col_end].is_ascii_alphanumeric()
                                        && bytes[col_end] != b'_';
                                if !before_ok || !after_ok {
                                    start = col_end;
                                    continue;
                                }
                            }
                            let entry = lua.create_table()?;
                            entry.set("row", row_idx + 1)?;
                            entry.set("col_start", col_start)?;
                            entry.set("col_end", col_end)?;
                            results.push(entry)?;
                            start = col_end;
                        }
                    }
                    Ok(results)
                })?;
            api.set("search", f)?;
        }

        // rift.get_window_size() -> rows, cols
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, ()| {
                let s = sh.borrow_mut();
                Ok((i64::from(s.window_size.0), i64::from(s.window_size.1)))
            })?;
            api.set("get_window_size", f)?;
        }

        Ok(())
    }

    pub(super) fn register_keymaps(
        lua: &Lua,
        api: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        // rift.exec_action(action) - fire an editor action by name, or a plugin action as "plugin:<id>"
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, action: String| {
                let action = parse_action("rift.exec_action", &action)?;
                sh.borrow_mut()
                    .mutations
                    .push(PluginMutation::ExecAction(action));
                Ok(())
            })?;
            api.set("exec_action", f)?;
        }

        // rift.map(mode, keys, action) - register a key binding.
        // action: action string ("editor:save", "plugin:<id>" for rift.register_action ids) or a
        // function, registered as a generated plugin-owned action that rift.plugins.unload removes.
        {
            let sh = Rc::clone(shared);
            let next_map_action = std::cell::Cell::new(1_u64);
            let f = lua.create_function(
                move |lua, (mode, keys, action): (String, String, LuaValue)| {
                    let plugin_name = sh.borrow_mut().current_plugin.clone();
                    let action = match action {
                        LuaValue::String(s) => {
                            let action = s.to_str()?.to_string();
                            parse_action("rift.map", &action)?;
                            action
                        }
                        LuaValue::Function(callback) => {
                            let id = format!("map#{}", next_map_action.get());
                            next_map_action.set(next_map_action.get() + 1);
                            let actions: LuaTable = lua.globals().get("_rift_actions")?;
                            let entry = lua.create_table()?;
                            entry.set("fn", callback)?;
                            if let Some(name) = &plugin_name {
                                entry.set("plugin", name.as_str())?;
                            }
                            actions.set(id.as_str(), entry)?;
                            format!("plugin:{id}")
                        }
                        other => {
                            return Err(LuaError::RuntimeError(format!(
                                "rift.map: action must be a string or function, got {}",
                                other.type_name()
                            )))
                        }
                    };
                    sh.borrow_mut().mutations.push(PluginMutation::MapKey {
                        mode: mode.clone(),
                        keys: keys.clone(),
                        action,
                    });
                    if let Some(ref name) = plugin_name {
                        let plugin_keymaps: LuaTable = lua.globals().get("_rift_plugin_keymaps")?;
                        let list: Option<LuaTable> = plugin_keymaps.get(name.as_str())?;
                        let list = if let Some(t) = list {
                            t
                        } else {
                            let t = lua.create_table()?;
                            plugin_keymaps.set(name.as_str(), t.clone())?;
                            t
                        };
                        let entry = lua.create_table()?;
                        entry.set("mode", mode)?;
                        entry.set("keys", keys)?;
                        list.push(entry)?;
                    }
                    Ok(())
                },
            )?;
            api.set("map", f)?;
        }

        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, (row, opts): (usize, Option<LuaTable>)| {
                let buf = opts_target(&sh, opts.as_ref())?;
                let mut s = sh.borrow_mut();
                s.queue_buffer_change(PluginMutation::CenterOnLine {
                    buf: DocumentId::new(buf),
                    row,
                });
                Ok(())
            })?;
            api.set("center_on_line", f)?;
        }

        // rift.unmap(mode, keys) - remove a key binding
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, (mode, keys): (String, String)| {
                sh.borrow_mut()
                    .mutations
                    .push(PluginMutation::UnmapKey { mode, keys });
                Ok(())
            })?;
            api.set("unmap", f)?;
        }

        Ok(())
    }

    pub(super) fn register_windows(
        lua: &Lua,
        api: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        // rift.windows - window management sub-table
        let windows = lua.create_table()?;

        // rift.windows.move(direction) - move focused window in a direction
        // direction: "left" | "right" | "up" | "down"
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, dir: String| {
                use crate::split::navigation::Direction;
                let direction = match dir.as_str() {
                    "left" => Direction::Left,
                    "right" => Direction::Right,
                    "up" => Direction::Up,
                    "down" => Direction::Down,
                    _ => {
                        return Err(mlua::Error::RuntimeError(format!(
                            "unknown direction: {dir}"
                        )))
                    }
                };
                sh.borrow_mut().mutations.push(PluginMutation::MoveWindow {
                    win: None,
                    direction,
                });
                Ok(())
            })?;
            windows.set("move", f)?;
        }

        // rift.windows.exchange() - swap focused window contents with previously focused window
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, ()| {
                sh.borrow_mut().mutations.push(PluginMutation::SwapWindows);
                Ok(())
            })?;
            windows.set("exchange", f)?;
        }

        // rift.windows.focus_prev() - focus the previously focused window
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, ()| {
                sh.borrow_mut()
                    .mutations
                    .push(PluginMutation::FocusPreviousWindow);
                Ok(())
            })?;
            windows.set("focus_prev", f)?;
        }

        Self::register_window_queries(lua, &windows, shared)?;
        api.set("windows", windows)?;
        Ok(())
    }

    fn register_window_queries(
        lua: &Lua,
        windows: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        // rift.windows.list() -> array of { id, buf, row, col, rows, cols }
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |lua, ()| {
                let s = sh.borrow_mut();
                let t = lua.create_table()?;
                for (i, w) in s.win_list.iter().enumerate() {
                    let entry = lua.create_table()?;
                    entry.set("id", lua_int(w.id))?;
                    entry.set(
                        "buf",
                        super::handles_api::buf_value(
                            lua,
                            u64::try_from(w.buf).map_err(LuaError::external)?,
                        )?,
                    )?;
                    entry.set("row", lua_int(w.row))?;
                    entry.set("col", lua_int(w.col))?;
                    entry.set("rows", lua_int(w.rows))?;
                    entry.set("cols", lua_int(w.cols))?;
                    t.set(i + 1, entry)?;
                }
                Ok(t)
            })?;
            windows.set("list", f)?;
        }

        // rift.windows.current() -> integer window id of the focused window
        {
            let sh = Rc::clone(shared);
            let f =
                lua.create_function(move |_, ()| Ok(lua_int(sh.borrow_mut().focused_win_id)))?;
            windows.set("current", f)?;
        }

        // rift.windows.previous() -> integer window id of the previously focused window, or nil
        {
            let sh = Rc::clone(shared);
            let f =
                lua.create_function(move |_, ()| Ok(sh.borrow_mut().previous_win_id.map(lua_int)))?;
            windows.set("previous", f)?;
        }

        // rift.windows.navigate(direction) - move focus to adjacent window
        // direction: "left" | "right" | "up" | "down"
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, dir: String| {
                use crate::command_line::commands::types::SplitSubcommand;
                use crate::split::{navigation::Direction, tree::SplitDirection};
                let dir = match dir.as_str() {
                    "left" => Direction::Left,
                    "right" => Direction::Right,
                    "up" => Direction::Up,
                    "down" => Direction::Down,
                    _ => {
                        return Err(mlua::Error::RuntimeError(format!(
                            "unknown direction: {dir}"
                        )))
                    }
                };
                sh.borrow_mut()
                    .mutations
                    .push(PluginMutation::ExecAction(Action::Editor(
                        EditorAction::SplitWindow {
                            direction: SplitDirection::Horizontal,
                            subcommand: SplitSubcommand::Navigate(dir),
                        },
                    )));
                Ok(())
            })?;
            windows.set("navigate", f)?;
        }

        Ok(())
    }

    pub(super) fn register_filetypes(
        lua: &Lua,
        api: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        // rift.register_filetype(ext, lang_name) - map a file extension to a language name
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, (ext, lang_name): (String, String)| {
                sh.borrow_mut()
                    .mutations
                    .push(PluginMutation::RegisterFiletype { ext, lang_name });
                Ok(())
            })?;
            api.set("register_filetype", f)?;
        }

        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(
                move |_, (lang_name, so_path, fn_name): (String, String, String)| {
                    sh.borrow_mut()
                        .mutations
                        .push(PluginMutation::RegisterGrammar {
                            lang_name,
                            so_path,
                            fn_name,
                        });
                    Ok(())
                },
            )?;
            api.set("register_grammar", f)?;
        }

        Ok(())
    }
}

fn mode_entry_action(name: &str) -> LuaResult<EditorAction> {
    Ok(match name {
        "normal" => EditorAction::EnterNormalMode,
        "insert" => EditorAction::EnterInsertMode,
        "replace" => EditorAction::EnterReplaceMode,
        "visual" => EditorAction::EnterVisualChar,
        "visual_line" => EditorAction::EnterVisualLine,
        "visual_block" => EditorAction::EnterVisualBlock,
        "command" => EditorAction::EnterCommandMode,
        "search" => EditorAction::EnterSearchMode,
        "rename" => EditorAction::LspRename,
        "operator_pending" => {
            return Err(LuaError::RuntimeError(
                "rift.mode.set: operator_pending cannot be entered directly".into(),
            ))
        }
        other => {
            return Err(LuaError::RuntimeError(format!(
                "rift.mode.set: unknown mode \"{other}\""
            )))
        }
    })
}

fn register_mode(lua: &Lua, api: &LuaTable, shared: &Rc<RefCell<LuaSharedState>>) -> LuaResult<()> {
    let sh = Rc::clone(shared);
    let get_mode = lua.create_function(move |_, ()| Ok(sh.borrow().mode.clone()))?;
    let mode = lua.create_table()?;
    mode.set("get", get_mode.clone())?;
    let sh = Rc::clone(shared);
    let set_mode =
        lua.create_function(move |_, (name, callback): (String, Option<LuaFunction>)| {
            if callback.is_some() {
                return Err(LuaError::RuntimeError(
                    "rift.mode.set callbacks are not supported yet".into(),
                ));
            }
            let action = mode_entry_action(&name)?;
            sh.borrow_mut()
                .mutations
                .push(PluginMutation::ExecAction(Action::Editor(action)));
            Ok(())
        })?;
    mode.set("set", set_mode)?;
    api.set("mode", mode)?;
    api.set("get_mode", get_mode)
}
