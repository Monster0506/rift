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

fn parse_kind(kind: Option<&str>, text: &str) -> LuaResult<RangeKind> {
    match kind {
        Some("char") => Ok(RangeKind::Charwise),
        Some("line") => Ok(RangeKind::Linewise),
        Some("block") => Ok(RangeKind::Blockwise),
        Some(other) => Err(error(format!(
            "rift.reg.set: unknown kind \"{other}\"; expected char, line or block"
        ))),
        None if text.ends_with('\n') => Ok(RangeKind::Linewise),
        None => Ok(RangeKind::Charwise),
    }
}

fn is_unnamed(name: Option<&str>) -> bool {
    matches!(name, None | Some("" | "\""))
}

const fn kind_label(kind: RangeKind) -> &'static str {
    match kind {
        RangeKind::Charwise => "char",
        RangeKind::Linewise => "line",
        RangeKind::Blockwise => "block",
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
    clipboard.set("system", register_system(lua, shared)?)?;
    Ok(clipboard)
}

fn register_reg(lua: &Lua, shared: &Shared) -> LuaResult<LuaTable> {
    let reg = lua.create_table()?;
    let sh = Rc::clone(shared);
    reg.set(
        "get",
        lua.create_function(move |lua, name: Option<String>| {
            let state = sh.borrow();
            if is_unnamed(name.as_deref()) {
                return state
                    .clipboard_ring
                    .first()
                    .map(|(text, kind)| entry_table(lua, text, kind))
                    .transpose();
            }
            let name = name.unwrap_or_default();
            state
                .registers
                .get(&name)
                .map(|(text, kind)| entry_table(lua, text, kind))
                .transpose()
        })?,
    )?;
    let sh = Rc::clone(shared);
    reg.set(
        "set",
        lua.create_function(
            move |_, (name, text, kind): (Option<String>, String, Option<String>)| {
                let kind = parse_kind(kind.as_deref(), &text)?;
                if is_unnamed(name.as_deref()) {
                    if !text.is_empty() {
                        sh.borrow_mut()
                            .mutations
                            .push(PluginMutation::Yank { text, kind });
                    }
                    return Ok(());
                }
                let name = name.unwrap_or_default();
                let mut state = sh.borrow_mut();
                if text.is_empty() {
                    state.registers.remove(&name);
                } else {
                    state.registers.insert(name, (text, kind_label(kind)));
                }
                Ok(())
            },
        )?,
    )?;
    let sh = Rc::clone(shared);
    reg.set(
        "list",
        lua.create_function(move |lua, ()| {
            let state = sh.borrow();
            let mut names: Vec<String> = state.registers.keys().cloned().collect();
            names.sort();
            lua.create_sequence_from(names)
        })?,
    )?;
    Ok(reg)
}

pub(super) fn register(lua: &Lua, api: &LuaTable, shared: &Shared) -> LuaResult<()> {
    api.set("clipboard", register_ring(lua, shared)?)?;
    api.set("reg", register_reg(lua, shared)?)
}
