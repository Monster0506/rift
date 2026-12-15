use super::{LuaHost, LuaSharedState, PluginMutation};
use crate::floating_window::plugin_float::{FloatSpec, MIN_SIZE};
use mlua::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

const REGISTRY_KEY: &str = "rift.float_handles";
const OPTIONS: &[&str] = &["lines", "title", "row", "col", "width", "height", "focus"];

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

/// A whole number option no smaller than `min`, or `None` when absent.
fn size_option(opts: &LuaTable, what: &str, name: &str, min: i64) -> LuaResult<Option<usize>> {
    opts.get::<Option<i64>>(name)?
        .map(|value| {
            usize::try_from(value)
                .ok()
                .filter(|_| value >= min)
                .ok_or_else(|| error(format!("{what}: {name} must be at least {min}")))
        })
        .transpose()
}

/// The float `opts` describe. Fields `opts` leaves out keep their value from
/// `base`, so an update can move a float without resending its lines.
fn spec(opts: &LuaTable, base: Option<&FloatSpec>, what: &str) -> LuaResult<FloatSpec> {
    super::prompts_api::reject_unknown(opts, what, OPTIONS)?;
    let lines = match opts.get::<LuaValue>("lines")? {
        LuaValue::Table(table) => table
            .sequence_values::<String>()
            .collect::<LuaResult<_>>()?,
        LuaValue::Nil => base
            .map(|base| base.lines.clone())
            .ok_or_else(|| error(format!("{what} needs lines")))?,
        _ => return Err(error(format!("{what}: lines must be a list of strings"))),
    };
    let min_size = i64::try_from(MIN_SIZE).unwrap_or(i64::MAX);
    Ok(FloatSpec {
        title: opts
            .get::<Option<String>>("title")?
            .or_else(|| base.map(|base| base.title.clone()))
            .unwrap_or_default(),
        lines,
        row: size_option(opts, what, "row", 1)?
            .map(|row| row - 1)
            .or_else(|| base.and_then(|base| base.row)),
        col: size_option(opts, what, "col", 0)?.or_else(|| base.and_then(|base| base.col)),
        width: size_option(opts, what, "width", min_size)?
            .or_else(|| base.and_then(|base| base.width)),
        height: size_option(opts, what, "height", min_size)?
            .or_else(|| base.and_then(|base| base.height)),
        focus: opts
            .get::<Option<bool>>("focus")?
            .unwrap_or_else(|| base.is_none_or(|base| base.focus)),
    })
}

impl mlua::UserData for FloatHandle {
    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("is_valid", |lua, this, ()| {
            Ok(shared_state(lua)?.borrow().floats.contains_key(&this.id))
        });
        methods.add_method("close", |lua, this, ()| {
            let shared = shared_state(lua)?;
            let mut state = shared.borrow_mut();
            if state.floats.remove(&this.id).is_some() {
                state
                    .mutations
                    .push(PluginMutation::CloseFloat { id: this.id });
            }
            Ok(())
        });
        methods.add_method("update", |lua, this, opts: LuaTable| {
            let shared = shared_state(lua)?;
            let mut state = shared.borrow_mut();
            let Some(current) = state.floats.get(&this.id) else {
                return Err(error(format!("float {} is closed", this.id)));
            };
            let float = spec(&opts, Some(current), "float:update")?;
            state.floats.insert(this.id, float.clone());
            state
                .mutations
                .push(PluginMutation::OpenFloat { id: this.id, float });
            Ok(())
        });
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
            let float = spec(&opts, None, "rift.ui.float")?;
            let id = {
                let mut state = sh.borrow_mut();
                state.next_float_id += 1;
                let id = state.next_float_id;
                state.floats.insert(id, float.clone());
                state
                    .mutations
                    .push(PluginMutation::OpenFloat { id, float });
                id
            };
            float_value(lua, id)
        })?,
    )?;
    let sh = Rc::clone(shared);
    ui.set(
        "floats",
        lua.create_function(move |lua, ()| {
            let ids: Vec<u64> = sh.borrow().floats.keys().copied().collect();
            let list = lua.create_table()?;
            for id in ids {
                list.push(float_value(lua, id)?)?;
            }
            Ok(list)
        })?,
    )
}

impl LuaHost {
    /// The editor closed float `id` (Esc); its handle stops being valid.
    pub(in crate::plugin) fn forget_float(&self, id: u64) {
        self.shared.borrow_mut().floats.remove(&id);
    }
}
