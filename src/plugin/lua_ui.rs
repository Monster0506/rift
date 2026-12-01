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
    let ui = match api.get::<Option<LuaTable>>("ui")? {
        Some(ui) => ui,
        None => lua.create_table()?,
    };
    let sh = Rc::clone(shared);
    ui.set(
        "size",
        lua.create_function(move |lua, ()| {
            let (rows, cols) = sh.borrow().window_size;
            let size = lua.create_table()?;
            size.set("rows", rows)?;
            size.set("cols", cols)?;
            Ok(size)
        })?,
    )?;
    let sh = Rc::clone(shared);
    ui.set(
        "redraw",
        lua.create_function(move |_, ()| {
            sh.borrow_mut()
                .mutations
                .push(PluginMutation::RequestRedraw);
            Ok(())
        })?,
    )?;
    ui.set(
        "messages",
        lua.create_function(|_, _: LuaMultiValue| -> LuaResult<()> {
            Err(LuaError::RuntimeError(
                "rift.ui.messages is not supported yet".into(),
            ))
        })?,
    )?;
    api.set("ui", ui)
}
