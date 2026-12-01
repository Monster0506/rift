use super::LuaSharedState;
use crate::plugin::PluginMutation;
use mlua::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

pub(super) fn register(
    lua: &Lua,
    api: &LuaTable,
    shared: &Rc<RefCell<LuaSharedState>>,
) -> LuaResult<()> {
    let flat: LuaFunction = api.get("search")?;
    let search = lua.create_table()?;
    let sh = Rc::clone(shared);
    search.set(
        "pattern",
        lua.create_function(move |_, ()| Ok(sh.borrow().search_pattern.clone()))?,
    )?;
    let sh = Rc::clone(shared);
    search.set(
        "set_pattern",
        lua.create_function(
            move |_, (pattern, callback): (Option<String>, Option<LuaFunction>)| {
                if callback.is_some() {
                    return Err(LuaError::RuntimeError(
                        "rift.search.set_pattern callbacks are not supported yet".into(),
                    ));
                }
                if pattern.as_deref() == Some("") {
                    return Err(LuaError::RuntimeError(
                        "rift.search.set_pattern: pattern is empty; pass nil to clear".into(),
                    ));
                }
                sh.borrow_mut()
                    .mutations
                    .push(PluginMutation::SetSearchPattern(pattern));
                Ok(())
            },
        )?,
    )?;
    let meta = lua.create_table()?;
    meta.set(
        "__call",
        lua.create_function(move |_, (_, args): (LuaValue, LuaMultiValue)| {
            flat.call::<LuaValue>(args)
        })?,
    )?;
    search.set_metatable(Some(meta))?;
    api.set("search", search)
}
