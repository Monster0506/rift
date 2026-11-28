use std::cell::RefCell;
use std::rc::Rc;

use mlua::prelude::*;

use super::handles_api;
use super::{LuaSharedState, WinEntry};
use crate::plugin::lua_value::lua_int;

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
        methods.add_meta_method(LuaMetaMethod::ToString, |_, this, ()| {
            Ok(format!("win:{}", this.id))
        });
    }
}

struct WinArg(u64);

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

fn find(lua: &Lua, id: u64) -> LuaResult<Option<WinEntry>> {
    let state = state_rc(lua)?;
    let state = state.borrow();
    Ok(state.win_list.iter().find(|w| w.id == id).cloned())
}

fn open(lua: &Lua, id: u64) -> LuaResult<WinEntry> {
    find(lua, id)?.ok_or_else(|| LuaError::RuntimeError(format!("window {id} is closed")))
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
    t.set("top", lua_int(entry.top + 1))?;
    t.set("left", lua_int(entry.left))?;
    t.set("height", lua_int(entry.rows))?;
    t.set("width", lua_int(entry.cols))?;
    t.set("current", entry.id == focused)?;
    Ok(t)
}

fn win_value(lua: &Lua, id: u64) -> LuaResult<LuaAnyUserData> {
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

    let win = lua.create_table()?;
    win.set("list", list)?;
    win.set("previous", previous)?;
    win.set_metatable(Some(meta))?;
    api.set("win", win)?;
    Ok(())
}
