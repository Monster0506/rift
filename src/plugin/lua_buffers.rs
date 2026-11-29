use super::{
    buf_or_current, handles_api, opts_target, parse_action, windows_api, LuaHost, LuaSharedState,
};
use crate::document::runtime::ReadOnlyPolicy;
use crate::document::DocumentId;
use crate::plugin::lua_value::{lua_index, lua_int, value_from_lua, value_into_lua};
use crate::plugin::PluginMutation;
use mlua::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

type CreationArgs = (
    Option<String>,
    Vec<String>,
    Vec<(String, crate::annotations::value::Value)>,
);

impl LuaHost {
    pub(super) fn register_edits(
        lua: &Lua,
        api: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, (text, opts): (String, Option<LuaTable>)| {
                let buf = opts_target(&sh, opts.as_ref())?;
                let mut s = sh.borrow_mut();
                s.queue_buffer_change(PluginMutation::InsertAtCursor {
                    buf: DocumentId::new(buf),
                    text,
                });
                Ok(())
            })?;
            api.set("insert", f)?;
        }

        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, (n, opts): (i64, Option<LuaTable>)| {
                let buf = opts_target(&sh, opts.as_ref())?;
                if n > 0 {
                    let mut s = sh.borrow_mut();
                    let count = lua_index(n);
                    s.queue_buffer_change(PluginMutation::DeleteBefore {
                        buf: DocumentId::new(buf),
                        count,
                    });
                }
                Ok(())
            })?;
            api.set("delete_before", f)?;
        }

        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, (n, opts): (i64, Option<LuaTable>)| {
                let buf = opts_target(&sh, opts.as_ref())?;
                if n > 0 {
                    let mut s = sh.borrow_mut();
                    let count = lua_index(n);
                    s.queue_buffer_change(PluginMutation::DeleteForward {
                        buf: DocumentId::new(buf),
                        count,
                    });
                }
                Ok(())
            })?;
            api.set("delete_forward", f)?;
        }

        {
            let sh = Rc::clone(shared);
            let f =
                lua.create_function(move |_, (row, col, opts): (i64, i64, Option<LuaTable>)| {
                    let buf = opts_target(&sh, opts.as_ref())?;
                    let (row0, char_col) = {
                        let s = sh.borrow();
                        let snap = s.snapshot(buf).ok_or_else(|| {
                            LuaError::RuntimeError(format!("no open buffer {buf}"))
                        })?;
                        let row0 = usize::try_from(row)
                            .ok()
                            .and_then(|r| r.checked_sub(1))
                            .filter(|&r| r < snap.buffer.get_total_lines());
                        let char_col = row0.zip(usize::try_from(col).ok()).and_then(|(r, c)| {
                            snap.buffer.byte_col_to_char_col(r, c).map(|cc| (r, cc))
                        });
                        match char_col {
                            Some(pos) => pos,
                            None => {
                                return Err(LuaError::RuntimeError(
                                    "position out of range".to_owned(),
                                ));
                            }
                        }
                    };
                    sh.borrow_mut()
                        .queue_buffer_change(PluginMutation::SetCursor {
                            buf: DocumentId::new(buf),
                            row: row0 + 1,
                            col: char_col,
                        });
                    Ok(())
                })?;
            api.set("set_cursor", f)?;
        }

        Ok(())
    }

    pub(super) fn register_line_edits(
        lua: &Lua,
        api: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(
                move |_, (start, end_, lines, opts): (i64, i64, LuaTable, Option<LuaTable>)| {
                    let mut v = Vec::new();
                    for s in lines.sequence_values::<String>() {
                        v.push(s?);
                    }
                    let buf = opts_target(&sh, opts.as_ref())?;
                    if start >= 1 && end_ >= start {
                        let mut s = sh.borrow_mut();
                        let (start, end) = (lua_index(start), lua_index(end_));
                        s.queue_buffer_change(PluginMutation::ReplaceLines {
                            buf: DocumentId::new(buf),
                            start,
                            end,
                            lines: v,
                        });
                    }
                    Ok(())
                },
            )?;
            api.set("replace_lines", f)?;
        }

        // rift.set_cursor_hold_delay(ms) - set the CursorHold idle threshold in milliseconds
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, ms: u32| {
                sh.borrow_mut()
                    .mutations
                    .push(PluginMutation::SetCursorHoldDelay(ms));
                Ok(())
            })?;
            api.set("set_cursor_hold_delay", f)?;
        }

        Ok(())
    }

    pub(super) fn register_buffer_info(
        lua: &Lua,
        api: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |lua, opts: Option<LuaTable>| {
                let buf = opts_target(&sh, opts.as_ref())?;
                let s = sh.borrow();
                match s.snapshot(buf).and_then(|snap| snap.meta.filetype.as_ref()) {
                    Some(ft) => Ok(LuaValue::String(lua.create_string(ft)?)),
                    None => Ok(LuaValue::Nil),
                }
            })?;
            api.set("get_filetype", f)?;
        }

        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |lua, opts: Option<LuaTable>| {
                let buf = opts_target(&sh, opts.as_ref())?;
                let s = sh.borrow();
                match s
                    .snapshot(buf)
                    .and_then(|snap| snap.meta.file_path.as_ref())
                {
                    Some(p) => Ok(LuaValue::String(lua.create_string(p)?)),
                    None => Ok(LuaValue::Nil),
                }
            })?;
            api.set("get_filepath", f)?;
        }

        // rift.get_buf_list() -> sequence of { id, name, is_dirty, is_current, kind, path, line_count, is_read_only }
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |lua, ()| {
                let s = sh.borrow_mut();
                let result = lua.create_table()?;
                for (i, b) in s
                    .buf_list
                    .iter()
                    .filter(|b| s.snapshot(b.id as u64).is_some())
                    .enumerate()
                {
                    let entry = lua.create_table()?;
                    entry.set("id", lua_int(b.id))?;
                    entry.set("name", b.name.as_str())?;
                    entry.set("is_dirty", b.is_dirty)?;
                    entry.set("is_current", b.is_current)?;
                    entry.set("kind", b.kind.as_str())?;
                    entry.set("line_count", lua_int(b.line_count))?;
                    entry.set("is_read_only", b.is_read_only)?;
                    if let Some(ref p) = b.path {
                        entry.set("path", p.as_str())?;
                    }
                    result.set(i + 1, entry)?;
                }
                Ok(result)
            })?;
            api.set("get_buf_list", f)?;
        }

        {
            let sh = Rc::clone(shared);
            let buf_fn = lua.create_function(
                move |lua, (_, id): (LuaValue, Option<handles_api::BufArg>)| {
                    let id = sh.borrow().target(id.map(|b| b.0))?;
                    handles_api::buf_value(lua, id)
                },
            )?;
            let meta = lua.create_table()?;
            meta.set("__call", buf_fn)?;
            let buf = lua.create_table()?;
            let sh = Rc::clone(shared);
            let list = lua.create_function(move |lua, ()| {
                let ids: Vec<u64> = sh.borrow().buf_list.iter().map(|b| b.id as u64).collect();
                let result = lua.create_table()?;
                for (i, id) in ids.into_iter().enumerate() {
                    result.set(i + 1, handles_api::buf_value(lua, id)?)?;
                }
                Ok(result)
            })?;
            buf.set("list", list)?;
            buf.set_metatable(Some(meta))?;
            api.set("buf", buf)?;
        }

        Ok(())
    }

    pub(super) fn register_buffer_ops(
        lua: &Lua,
        api: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, opts: Option<LuaTable>| {
                let buf = opts_target(&sh, opts.as_ref())?;
                let s = sh.borrow();
                Ok(s.snapshot(buf)
                    .map_or_else(|| "file".to_string(), |snap| snap.meta.kind.clone()))
            })?;
            api.set("buf_kind", f)?;
        }

        // rift.switch_buf(buf_id) - switch the active buffer to the given ID
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, id: handles_api::BufArg| {
                let mut s = sh.borrow_mut();
                let id = s.target(Some(id.0))?;
                s.buf_id = usize::try_from(id).map_err(LuaError::external)?;
                for entry in &mut s.buf_list {
                    entry.is_current = entry.id as u64 == id;
                }
                s.synced.buf_list = None;
                s.mutations
                    .push(PluginMutation::SwitchToBuffer(DocumentId::new(id)));
                Ok(())
            })?;
            api.set("switch_buf", f)?;
        }

        // rift.open_file(path [, force]) - open a file, optionally discarding unsaved changes
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, (path, force): (String, Option<bool>)| {
                sh.borrow_mut().mutations.push(PluginMutation::OpenFile {
                    path,
                    force: force.unwrap_or(false),
                });
                Ok(())
            })?;
            api.set("open_file", f)?;
        }

        {
            let sh = Rc::clone(shared);
            let f =
                lua.create_function(move |_, (force, opts): (Option<bool>, Option<LuaTable>)| {
                    let buf = opts_target(&sh, opts.as_ref())?;
                    sh.borrow_mut().mutations.push(PluginMutation::CloseBuffer {
                        buf: DocumentId::new(buf),
                        force: force.unwrap_or(false),
                    });
                    Ok(())
                })?;
            api.set("close_buf", f)?;
        }

        // rift.create_scratch_buf(name, lines) - create an in-memory buffer
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |lua, (name, lines): (String, LuaTable)| {
                let mut v = Vec::new();
                for s in lines.sequence_values::<String>() {
                    v.push(s?);
                }
                let mut s = sh.borrow_mut();
                let id = s.create_local_buf("scratch", Some(&name), &v, false)?;
                s.mutations.push(PluginMutation::CreateScratchBuf {
                    id: DocumentId::new(id),
                    name,
                    lines: v,
                });
                handles_api::buf_value(lua, id)
            })?;
            api.set("create_scratch_buf", f)?;
        }

        {
            let sh = Rc::clone(shared);
            let f =
                lua.create_function(move |_, (force, opts): (Option<bool>, Option<LuaTable>)| {
                    let buf = opts_target(&sh, opts.as_ref())?;
                    sh.borrow_mut()
                        .mutations
                        .push(PluginMutation::ReloadBuffer {
                            buf: DocumentId::new(buf),
                            force: force.unwrap_or(false),
                        });
                    Ok(())
                })?;
            api.set("reload_buf", f)?;
        }

        Ok(())
    }

    pub(super) fn register_buffer_kind(
        lua: &Lua,
        api: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        {
            let sh = Rc::clone(shared);
            let register = lua.create_function(move |lua, (name, opts): (String, LuaTable)| {
                let mut s = sh.borrow_mut();
                if !s.is_active {
                    return Err(LuaError::RuntimeError(
                        "cannot register buffer kind: plugin generation is retired".to_string(),
                    ));
                }

                if name.trim().is_empty() {
                    return Err(LuaError::RuntimeError(
                        "register_buffer_kind: name must not be empty".to_string(),
                    ));
                }

                let on_close: Option<LuaFunction> = opts.get("on_close")?;
                if on_close.is_none() {
                    return Err(LuaError::RuntimeError(
                        "register_buffer_kind requires on_close".to_string(),
                    ));
                }

                let read_only: Option<String> = opts.get("read_only")?;
                let read_only = match read_only.as_deref() {
                    Some("readonly" | "read_only" | "fixed" | "fixed_readonly") => {
                        ReadOnlyPolicy::FixedReadOnly
                    }
                    Some("writable" | "fixed_writable") => ReadOnlyPolicy::FixedWritable,
                    Some("override" | "document_override") | None => {
                        ReadOnlyPolicy::DocumentOverride
                    }
                    Some(other) => {
                        return Err(LuaError::RuntimeError(format!(
                            "invalid read_only policy: '{other}'"
                        )));
                    }
                };

                let close_opt: Option<String> = opts.get("close")?;
                if let Some(cl) = &close_opt {
                    match cl.as_str() {
                        "confirm" | "confirm_dirty" | "discard" | "discard_dirty" => {}
                        other => {
                            return Err(LuaError::RuntimeError(format!(
                                "invalid close policy: '{other}'"
                            )));
                        }
                    }
                }

                let key_fallback_opt: Option<String> = opts.get("key_fallback")?;
                if let Some(kf) = &key_fallback_opt {
                    match kf.as_str() {
                        "normal" | "global" | "none" => {}
                        other => {
                            return Err(LuaError::RuntimeError(format!(
                                "invalid key_fallback policy: '{other}'"
                            )));
                        }
                    }
                }

                let kinds: LuaTable = lua.globals().get("_rift_buffer_kinds")?;
                let entry = lua.create_table()?;
                entry.set("opts", opts.clone())?;
                entry.set("read_only", read_only == ReadOnlyPolicy::FixedReadOnly)?;
                if let Some(plugin) = s.current_plugin.as_deref() {
                    entry.set("plugin", plugin)?;
                }
                kinds.set(name.as_str(), entry)?;
                s.mutations.push(PluginMutation::RegisterBufferKind {
                    name,
                    read_only,
                    close: close_opt,
                    key_fallback: key_fallback_opt,
                    display_name: opts.get("display_name")?,
                    help_lines: opts
                        .get::<Option<LuaTable>>("help_lines")?
                        .map(|lines| lines.sequence_values::<String>().collect())
                        .transpose()?,
                    has_on_close: true,
                    has_on_action: opts.get::<Option<LuaFunction>>("on_action")?.is_some(),
                    has_on_save: opts.get::<Option<LuaFunction>>("on_save")?.is_some(),
                });
                Ok(())
            })?;
            api.set("register_buffer_kind", register)?;
        }
        Ok(())
    }

    fn register_buffer_open(
        lua: &Lua,
        api: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        {
            let sh = Rc::clone(shared);
            let open =
                lua.create_function(move |lua, (path, opts): (String, Option<LuaTable>)| {
                    let (force, win) = match &opts {
                        Some(opts) => (
                            opts.get::<Option<bool>>("force")?.unwrap_or(false),
                            opts.get::<Option<windows_api::WinArg>>("win")?
                                .map(|win| win.0),
                        ),
                        None => (false, None),
                    };
                    let mut s = sh.borrow_mut();
                    if let Some(win) = win {
                        if !s.win_list.iter().any(|entry| entry.id == win) {
                            return Err(LuaError::RuntimeError(format!("no open window {win}")));
                        }
                    }
                    if let Some(existing) = s.find_open_path(&path) {
                        if force {
                            s.mutations.push(PluginMutation::ReloadBuffer {
                                buf: DocumentId::new(existing),
                                force: true,
                            });
                        }
                        if let Some(win) = win {
                            s.mutations.push(PluginMutation::SetWindowBuffer {
                                win,
                                buf: DocumentId::new(existing),
                            });
                        }
                        return handles_api::buf_value(lua, existing);
                    }
                    let id = s.reserve_local_buf("file", None, &[], false, Some(&path))?;
                    s.mutations.push(PluginMutation::OpenBuffer {
                        id: DocumentId::new(id),
                        path,
                    });
                    if let Some(win) = win {
                        s.mutations.push(PluginMutation::SetWindowBuffer {
                            win,
                            buf: DocumentId::new(id),
                        });
                    }
                    handles_api::buf_value(lua, id)
                })?;
            let buf: LuaTable = api.get("buf")?;
            buf.set("open", open)?;
        }
        Ok(())
    }
    pub(super) fn register_buffer_create(
        lua: &Lua,
        api: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        {
            let sh = Rc::clone(shared);
            let create =
                lua.create_function(move |lua, (kind, opts): (String, Option<LuaTable>)| {
                    let (title, lines, vars) = Self::creation_args(opts.as_ref())?;
                    Self::create_now(lua, &sh, kind, title, lines, vars)
                })?;
            api.set("create_buffer", create)?;
        }
        {
            let sh = Rc::clone(shared);
            let create = lua.create_function(move |lua, opts: LuaTable| {
                let scratch: Option<bool> = opts.get("scratch")?;
                let kind: Option<String> = opts.get("kind")?;
                let kind = match (scratch, kind) {
                    (Some(true), Some(kind)) if kind != "scratch" => {
                        return Err(LuaError::RuntimeError(format!(
                            "scratch buffers have kind \"scratch\", not \"{kind}\""
                        )));
                    }
                    (_, kind) => kind.unwrap_or_else(|| "scratch".to_string()),
                };
                let (title, lines, vars) = Self::creation_args(Some(&opts))?;
                let name: Option<String> = opts.get("name")?;
                Self::create_now(lua, &sh, kind, title.or(name), lines, vars)
            })?;
            let buf: LuaTable = api.get("buf")?;
            buf.set("create", create)?;
        }
        Self::register_buffer_open(lua, api, shared)?;

        {
            let sh = Rc::clone(shared);
            let map = lua.create_function(
                move |_, (kind, _, keys, action): (String, String, String, String)| {
                    let mut s = sh.borrow_mut();
                    parse_action("rift.map_buffer_kind", &action)?;
                    if !s.is_active {
                        return Err(LuaError::RuntimeError(
                            "cannot map buffer kind: plugin generation is retired".to_string(),
                        ));
                    }
                    s.mutations
                        .push(PluginMutation::MapKeyKind { kind, keys, action });
                    Ok(())
                },
            )?;
            api.set("map_buffer_kind", map)?;
        }

        {
            let sh = Rc::clone(shared);
            let unmap =
                lua.create_function(move |_, (kind, _, keys): (String, String, String)| {
                    let mut s = sh.borrow_mut();
                    if !s.is_active {
                        return Err(LuaError::RuntimeError(
                            "cannot unmap buffer kind: plugin generation is retired".to_string(),
                        ));
                    }
                    s.mutations
                        .push(PluginMutation::UnmapKeyKind { kind, keys });
                    Ok(())
                })?;
            api.set("unmap_buffer_kind", unmap)?;
        }
        Ok(())
    }
    fn creation_args(opts: Option<&LuaTable>) -> LuaResult<CreationArgs> {
        let Some(opts) = opts else {
            return Ok((None, Vec::new(), Vec::new()));
        };
        let title: Option<String> = opts.get("title")?;
        let lines: Vec<String> = match opts.get::<Option<LuaTable>>("lines")? {
            Some(table) => table
                .sequence_values::<String>()
                .collect::<LuaResult<_>>()?,
            None => Vec::new(),
        };
        let mut vars = Vec::new();
        if let Some(table) = opts.get::<Option<LuaTable>>("vars")? {
            for pair in table.pairs::<String, LuaValue>() {
                let (key, value) = pair?;
                vars.push((key, value_from_lua(&value)?));
            }
        }
        Ok((title, lines, vars))
    }

    fn create_now(
        lua: &Lua,
        sh: &Rc<RefCell<LuaSharedState>>,
        kind: String,
        title: Option<String>,
        lines: Vec<String>,
        vars: Vec<(String, crate::annotations::value::Value)>,
    ) -> LuaResult<LuaAnyUserData> {
        let kinds: LuaTable = lua.globals().get("_rift_buffer_kinds")?;
        let read_only = kinds
            .get::<Option<LuaTable>>(kind.as_str())?
            .map_or(Ok(false), |entry| entry.get::<bool>("read_only"))?;
        let mut s = sh.borrow_mut();
        let id = s.create_local_buf(&kind, title.as_deref(), &lines, read_only)?;
        let local_vars = s.buffer_vars.entry(id).or_default();
        local_vars.extend(vars.iter().cloned());
        if let Some(title) = &title {
            local_vars.insert(
                "title".to_string(),
                crate::annotations::value::Value::Str(title.clone()),
            );
        }
        s.synced.buffer_vars = None;
        s.mutations.push(PluginMutation::CreateBuffer {
            id: DocumentId::new(id),
            kind,
            title,
            lines,
            vars,
        });
        handles_api::buf_value(lua, id)
    }

    pub(super) fn register_buffer_vars(
        lua: &Lua,
        api: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        {
            let sh = Rc::clone(shared);
            let get_var = lua.create_function(
                move |lua, (buf_id, key): (Option<handles_api::BufArg>, String)| {
                    let target_id = buf_or_current(&sh, buf_id.map(|b| b.0))?;
                    let s = sh.borrow_mut();
                    if !s.is_active {
                        return Ok(LuaValue::Nil);
                    }
                    let val = s
                        .buffer_vars
                        .get(&target_id)
                        .and_then(|vars| vars.get(&key))
                        .cloned();
                    drop(s);
                    val.map_or_else(|| Ok(LuaValue::Nil), |v| value_into_lua(v, lua))
                },
            )?;
            api.set("get_buffer_var", get_var)?;
        }

        {
            let sh = Rc::clone(shared);
            let set_var = lua.create_function(
                move |_, (buf_id, key, value): (Option<handles_api::BufArg>, String, LuaValue)| {
                    let target_id = buf_or_current(&sh, buf_id.map(|b| b.0))?;
                    let val = value_from_lua(&value)?;
                    let mut s = sh.borrow_mut();
                    if !s.is_active {
                        return Err(LuaError::RuntimeError(
                            "cannot set buffer var: plugin generation is retired".to_string(),
                        ));
                    }
                    s.buffer_vars
                        .entry(target_id)
                        .or_default()
                        .insert(key.clone(), val.clone());
                    s.synced.buffer_vars = None;
                    s.mutations.push(PluginMutation::SetBufferVar {
                        buf: DocumentId::new(target_id),
                        key,
                        value: val,
                    });
                    Ok(())
                },
            )?;
            api.set("set_buffer_var", set_var)?;
        }

        Ok(())
    }
}
