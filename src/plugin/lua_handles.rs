use std::cell::RefCell;
use std::rc::Rc;

use mlua::prelude::*;

use super::{BufSnapshot, LuaSharedState, PluginMutation};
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
        .ok_or_else(|| LuaError::RuntimeError(format!("buffer {id} is closed")))?;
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
