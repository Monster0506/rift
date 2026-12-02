use super::{handles_api, windows_api, LuaHost, LuaSharedState};
use crate::document::runtime::ReadOnlyPolicy;
use crate::document::DocumentId;
use crate::plugin::lua_value::value_from_lua;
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
    pub(super) fn register_buffers(
        lua: &Lua,
        api: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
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
        Self::register_buffer_kind(lua, api, shared)?;
        Self::register_buffer_open(lua, api, shared)?;
        Self::register_buffer_create(lua, api, shared)
    }

    fn register_buffer_kind(
        lua: &Lua,
        api: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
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
                    "rift.buf.kind_register: name must not be empty".to_string(),
                ));
            }

            let on_close: Option<LuaFunction> = opts.get("on_close")?;
            if on_close.is_none() {
                return Err(LuaError::RuntimeError(
                    "rift.buf.kind_register requires on_close".to_string(),
                ));
            }

            let read_only: Option<String> = opts.get("read_only")?;
            let read_only = match read_only.as_deref() {
                Some("readonly" | "read_only" | "fixed" | "fixed_readonly") => {
                    ReadOnlyPolicy::FixedReadOnly
                }
                Some("writable" | "fixed_writable") => ReadOnlyPolicy::FixedWritable,
                Some("override" | "document_override") | None => ReadOnlyPolicy::DocumentOverride,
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
        let buf: LuaTable = api.get("buf")?;
        buf.set("kind_register", register)
    }

    fn register_buffer_open(
        lua: &Lua,
        api: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        let sh = Rc::clone(shared);
        let open = lua.create_function(move |lua, (path, opts): (String, Option<LuaTable>)| {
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
        buf.set("open", open)
    }

    fn register_buffer_create(
        lua: &Lua,
        api: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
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
        buf.set("create", create)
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
}
