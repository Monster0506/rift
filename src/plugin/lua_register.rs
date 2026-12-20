use super::LuaSharedState;
use crate::plugin::PluginMutation;
use crate::register::Register;
use mlua::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

type Shared = Rc<RefCell<LuaSharedState>>;

fn error(message: impl Into<String>) -> LuaError {
    LuaError::RuntimeError(message.into())
}

fn parse_name(api: &str, name: &str) -> LuaResult<Register> {
    let mut chars = name.chars();
    match (chars.next(), chars.next()) {
        (Some(ch @ 'A'..='Z'), None) => Ok(Register::Mark(ch)),
        (Some(ch), None) => Register::from_char(ch)
            .ok_or_else(|| error(format!("{api}: no register named {name:?}"))),
        _ => Err(error(format!(
            "{api}: register names are one character, got {name:?}"
        ))),
    }
}

fn entries(state: &LuaSharedState) -> impl Iterator<Item = (char, &str, &'static str)> {
    ('0'..='9')
        .zip(&state.clipboard_ring)
        .map(|(name, (text, kind))| (name, text.as_str(), *kind))
        .chain(
            state
                .registers
                .iter()
                .map(|(name, text, kind)| (*name, text.as_str(), *kind)),
        )
}

fn entry(lua: &Lua, name: Option<char>, text: &str, kind: &str) -> LuaResult<LuaTable> {
    let table = lua.create_table()?;
    if let Some(name) = name {
        table.set("name", name.to_string())?;
    }
    table.set("text", text)?;
    table.set("kind", kind)?;
    Ok(table)
}

fn system_entry(
    lua: &Lua,
    state: &mut LuaSharedState,
    name: Option<char>,
) -> LuaResult<Option<LuaTable>> {
    let pending = state
        .mutations
        .items
        .iter()
        .rev()
        .find_map(|(_, mutation)| match mutation {
            PluginMutation::SetSystemClipboard(text) => Some(text.as_str()),
            _ => None,
        });
    let text = pending.or_else(|| {
        state.system_clipboard.refresh();
        state.system_clipboard.text()
    });
    let Some(text) = text.filter(|text| !text.is_empty()) else {
        return Ok(None);
    };
    let text = crate::clipboard::normalize_newlines(text);
    let kind = if text.ends_with('\n') { "line" } else { "char" };
    entry(lua, name, &text, kind).map(Some)
}

pub(super) fn register(lua: &Lua, api: &LuaTable, shared: &Shared) -> LuaResult<()> {
    let reg = lua.create_table()?;
    let sh = Rc::clone(shared);
    reg.set(
        "get",
        lua.create_function(move |lua, name: String| {
            let wanted = match parse_name("rift.reg.get", &name)? {
                Register::Unnamed => '0',
                Register::System => return system_entry(lua, &mut sh.borrow_mut(), None),
                register => register.name(),
            };
            let state = sh.borrow();
            let found = entries(&state).find(|(name, _, _)| *name == wanted);
            found
                .map(|(_, text, kind)| entry(lua, None, text, kind))
                .transpose()
        })?,
    )?;
    let sh = Rc::clone(shared);
    reg.set(
        "list",
        lua.create_function(move |lua, ()| {
            let mut state = sh.borrow_mut();
            let rows = lua.create_table()?;
            for (name, text, kind) in entries(&state) {
                rows.push(entry(lua, Some(name), text, kind)?)?;
            }
            if let Some(system) = system_entry(lua, &mut state, Some('+'))? {
                rows.push(system)?;
            }
            Ok(rows)
        })?,
    )?;
    let sh = Rc::clone(shared);
    reg.set(
        "set",
        lua.create_function(
            move |_, (name, text, kind): (String, String, Option<String>)| {
                let register = parse_name("rift.reg.set", &name)?;
                let slot = match register {
                    Register::Named(slot) => Some(slot),
                    Register::System => None,
                    _ => {
                        return Err(error(format!(
                            "rift.reg.set: register {} is read-only",
                            register.name()
                        )))
                    }
                };
                let mut text = match crate::clipboard::normalize_newlines(&text) {
                    std::borrow::Cow::Borrowed(_) => text,
                    std::borrow::Cow::Owned(normalized) => normalized,
                };
                let kind =
                    super::clipboard_api::parse_kind("rift.reg.set", kind.as_deref(), &text)?;
                let mut state = sh.borrow_mut();
                let Some(slot) = slot else {
                    if kind == crate::wrap::RangeKind::Linewise
                        && !text.is_empty()
                        && !text.ends_with('\n')
                    {
                        text.push('\n');
                    }
                    return super::clipboard_api::set_system(&mut state, text);
                };
                let name = register.name();
                state.registers.retain(|(listed, _, _)| *listed != name);
                if !text.is_empty() {
                    let kind = match kind {
                        crate::wrap::RangeKind::Charwise => "char",
                        crate::wrap::RangeKind::Linewise => "line",
                        crate::wrap::RangeKind::Blockwise => "block",
                    };
                    let index = state
                        .registers
                        .partition_point(|(key, _, _)| key.is_ascii_lowercase() && *key < name);
                    state.registers.insert(index, (name, text.clone(), kind));
                }
                state
                    .mutations
                    .push(PluginMutation::SetRegister { slot, text, kind });
                Ok(())
            },
        )?,
    )?;
    api.set("reg", reg)
}
