use super::{LuaSharedState, PluginMutation};
use crate::floating_window::popup::PopupContent;
use mlua::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

const REGISTRY_KEY: &str = "rift.float_handles";
const UNSUPPORTED: [&str; 11] = [
    "row", "col", "width", "height", "anchor", "relative", "border", "style", "on_close", "buf",
    "enter",
];

pub(super) struct FloatHandle {
    id: u64,
}

fn error(message: impl Into<String>) -> LuaError {
    LuaError::RuntimeError(message.into())
}

fn shared_state(lua: &Lua) -> LuaResult<Rc<RefCell<LuaSharedState>>> {
    lua.app_data_ref::<Rc<RefCell<LuaSharedState>>>()
        .map(|shared| Rc::clone(&shared))
        .ok_or_else(|| error("plugin state unavailable"))
}

fn float_value(lua: &Lua, id: u64) -> LuaResult<LuaValue> {
    let cache = if let Some(cache) = lua.named_registry_value::<Option<LuaTable>>(REGISTRY_KEY)? {
        cache
    } else {
        let cache = lua.create_table()?;
        lua.set_named_registry_value(REGISTRY_KEY, cache.clone())?;
        cache
    };
    if let Some(existing) = cache.get::<Option<LuaValue>>(id)? {
        return Ok(existing);
    }
    let handle = lua.create_userdata(FloatHandle { id })?;
    cache.set(id, handle.clone())?;
    Ok(LuaValue::UserData(handle))
}

fn content(opts: &LuaTable, fallback_title: Option<&str>) -> LuaResult<PopupContent> {
    for key in UNSUPPORTED {
        if !opts.get::<LuaValue>(key)?.is_nil() {
            return Err(error(format!(
                "rift.ui.float option \"{key}\" is not supported yet"
            )));
        }
    }
    for key in ["focus", "keys"] {
        if !opts.get::<LuaValue>(key)?.is_nil() {
            return Err(error(format!(
                "rift.ui.float option \"{key}\" is not supported yet"
            )));
        }
    }
    let lines: Vec<String> = match opts.get::<LuaValue>("lines")? {
        LuaValue::Table(table) => table
            .sequence_values::<String>()
            .collect::<LuaResult<_>>()?,
        LuaValue::Nil => return Err(error("rift.ui.float needs lines")),
        _ => return Err(error("rift.ui.float: lines must be a list of strings")),
    };
    let title = match opts.get::<Option<String>>("title")? {
        Some(title) => title,
        None => fallback_title.unwrap_or_default().to_string(),
    };
    Ok(PopupContent::new(title, lines))
}

fn is_open(lua: &Lua, id: u64) -> LuaResult<bool> {
    Ok(shared_state(lua)?.borrow().float_open == Some(id))
}

impl mlua::UserData for FloatHandle {
    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("is_valid", |lua, this, ()| is_open(lua, this.id));
        methods.add_method("close", |lua, this, ()| {
            let shared = shared_state(lua)?;
            let mut state = shared.borrow_mut();
            if state.float_open == Some(this.id) {
                state.float_open = None;
                state.float_title = None;
                state.mutations.push(PluginMutation::CloseFloat);
            }
            Ok(())
        });
        methods.add_method("update", |lua, this, opts: LuaTable| {
            let shared = shared_state(lua)?;
            let mut state = shared.borrow_mut();
            if state.float_open != Some(this.id) {
                return Err(error(format!("float {} is closed", this.id)));
            }
            let popup = content(&opts, state.float_title.as_deref())?;
            if let Some(title) = opts.get::<Option<String>>("title")? {
                state.float_title = Some(title);
            }
            state.mutations.push(PluginMutation::OpenFloat(popup));
            Ok(())
        });
        for name in ["focus", "buf", "win"] {
            methods.add_method(name, move |_, _, ()| -> LuaResult<()> {
                Err(error(format!("f:{name} is not supported yet")))
            });
        }
        methods.add_meta_method(LuaMetaMethod::ToString, |_, this, ()| {
            Ok(format!("float:{}", this.id))
        });
    }
}

pub(super) fn register(
    lua: &Lua,
    ui: &LuaTable,
    shared: &Rc<RefCell<LuaSharedState>>,
) -> LuaResult<()> {
    let sh = Rc::clone(shared);
    ui.set(
        "float",
        lua.create_function(move |lua, opts: LuaTable| {
            let popup = content(&opts, None)?;
            let title = opts.get::<Option<String>>("title")?;
            let id = {
                let mut state = sh.borrow_mut();
                state.next_float_id += 1;
                let id = state.next_float_id;
                state.float_open = Some(id);
                state.float_title = title;
                state.mutations.push(PluginMutation::OpenFloat(popup));
                id
            };
            float_value(lua, id)
        })?,
    )?;
    let sh = Rc::clone(shared);
    ui.set(
        "floats",
        lua.create_function(move |lua, ()| {
            let open = sh.borrow().float_open;
            let list = lua.create_table()?;
            if let Some(id) = open {
                list.push(float_value(lua, id)?)?;
            }
            Ok(list)
        })?,
    )
}
