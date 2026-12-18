use super::LuaSharedState;
use crate::plugin::PluginMutation;
use crate::wrap::RangeKind;
use mlua::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

type Shared = Rc<RefCell<LuaSharedState>>;

fn error(message: impl Into<String>) -> LuaError {
    LuaError::RuntimeError(message.into())
}

fn entry_table(lua: &Lua, text: &str, kind: &str) -> LuaResult<LuaTable> {
    let entry = lua.create_table()?;
    entry.set("text", text)?;
    entry.set("kind", kind)?;
    Ok(entry)
}

pub(super) fn parse_kind(api: &str, kind: Option<&str>, text: &str) -> LuaResult<RangeKind> {
    match kind {
        Some("char") => Ok(RangeKind::Charwise),
        Some("line") => Ok(RangeKind::Linewise),
        Some("block") => Ok(RangeKind::Blockwise),
        Some(other) => Err(error(format!(
            "{api}: unknown kind \"{other}\"; expected char, line or block"
        ))),
        None if text.ends_with('\n') => Ok(RangeKind::Linewise),
        None => Ok(RangeKind::Charwise),
    }
}

fn register_system(lua: &Lua, shared: &Shared) -> LuaResult<LuaTable> {
    let system = lua.create_table()?;
    let sh = Rc::clone(shared);
    system.set(
        "get",
        lua.create_function(move |_, ()| {
            let mut state = sh.borrow_mut();
            state.system_clipboard.refresh_if_stale();
            Ok(state.system_clipboard.text().map(str::to_string))
        })?,
    )?;
    let sh = Rc::clone(shared);
    system.set(
        "refresh",
        lua.create_function(move |lua, callback: Option<LuaFunction>| {
            let text = {
                let mut state = sh.borrow_mut();
                state.system_clipboard.refresh();
                state.system_clipboard.text().map(str::to_string)
            };
            if let Some(callback) = callback {
                let delivered = text.clone();
                let deliver = lua.create_function(move |_, ()| {
                    callback.call::<()>((LuaNil, delivered.clone()))
                })?;
                let defer: LuaFunction = lua.globals().get::<LuaTable>("rift")?.get("defer")?;
                defer.call::<()>(deliver)?;
            }
            Ok(text)
        })?,
    )?;
    let sh = Rc::clone(shared);
    system.set(
        "set",
        lua.create_function(move |_, text: String| {
            if !cfg!(feature = "system_clipboard") {
                return Err(error(
                    "rift.clipboard.system.set: the system clipboard is not available in this build",
                ));
            }
            let mut state = sh.borrow_mut();
            state.system_clipboard.store(text.clone());
            state
                .mutations
                .push(PluginMutation::SetSystemClipboard(text));
            Ok(())
        })?,
    )?;
    Ok(system)
}

fn register_ring(lua: &Lua, shared: &Shared) -> LuaResult<LuaTable> {
    let clipboard = lua.create_table()?;
    let sh = Rc::clone(shared);
    clipboard.set(
        "ring",
        lua.create_function(move |lua, ()| {
            let state = sh.borrow();
            let rows = lua.create_table()?;
            for (text, kind) in &state.clipboard_ring {
                rows.push(entry_table(lua, text, kind)?)?;
            }
            Ok(rows)
        })?,
    )?;
    let sh = Rc::clone(shared);
    clipboard.set(
        "yank",
        lua.create_function(move |_, (text, kind): (String, Option<String>)| {
            let kind = parse_kind("rift.clipboard.yank", kind.as_deref(), &text)?;
            if !text.is_empty() {
                sh.borrow_mut()
                    .mutations
                    .push(PluginMutation::Yank { text, kind });
            }
            Ok(())
        })?,
    )?;
    clipboard.set("system", register_system(lua, shared)?)?;
    Ok(clipboard)
}

pub(super) fn register(lua: &Lua, api: &LuaTable, shared: &Shared) -> LuaResult<()> {
    api.set("clipboard", register_ring(lua, shared)?)
}
