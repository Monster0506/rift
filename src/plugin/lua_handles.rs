use std::cell::RefCell;
use std::rc::Rc;

use mlua::prelude::*;

use super::LuaSharedState;
use crate::plugin::lua_value::lua_int;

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
