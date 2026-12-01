use super::handles_api::BufArg;
use super::windows_api::WinArg;
use super::{LuaHost, LuaSharedState};
use crate::plugin::events::{event_spec, event_specs};
use crate::plugin::PluginMutation;
use mlua::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

const OPTION_KEYS: [&str; 10] = [
    "buf", "win", "pattern", "filetype", "kind", "name", "mode", "group", "once", "priority",
];

const MODE_NAMES: [&str; 10] = [
    "normal",
    "insert",
    "visual",
    "visual_line",
    "visual_block",
    "operator_pending",
    "replace",
    "rename",
    "command",
    "search",
];

struct Parsed {
    priority: i64,
    once: bool,
    group: Option<String>,
    filters: Option<LuaTable>,
}

fn is_known_event(name: &str) -> bool {
    event_spec(name).is_some()
        || name
            .strip_prefix("User:")
            .is_some_and(|rest| !rest.is_empty())
}

fn unknown_event(name: &str) -> LuaError {
    LuaError::RuntimeError(format!("unknown event \"{name}\""))
}

fn parse_options(lua: &Lua, opts: Option<&LuaTable>) -> LuaResult<Parsed> {
    let mut parsed = Parsed {
        priority: 0,
        once: false,
        group: None,
        filters: None,
    };
    let Some(opts) = opts else {
        return Ok(parsed);
    };
    let filters = lua.create_table()?;
    let mut has_filters = false;
    for pair in opts.pairs::<String, LuaValue>() {
        let (key, value) = pair?;
        if !OPTION_KEYS.contains(&key.as_str()) {
            return Err(LuaError::RuntimeError(format!(
                "unknown event option \"{key}\""
            )));
        }
        match key.as_str() {
            "priority" => parsed.priority = i64::from_lua(value, lua)?,
            "once" => parsed.once = bool::from_lua(value, lua)?,
            "group" => parsed.group = Some(String::from_lua(value, lua)?),
            "buf" => {
                filters.set(
                    "buf",
                    crate::plugin::lua_value::lua_int(BufArg::from_lua(value, lua)?.0),
                )?;
                has_filters = true;
            }
            "win" => {
                filters.set(
                    "win",
                    crate::plugin::lua_value::lua_int(WinArg::from_lua(value, lua)?.0),
                )?;
                has_filters = true;
            }
            "pattern" => {
                let pattern = String::from_lua(value, lua)?;
                let find: LuaFunction = lua.globals().get::<LuaTable>("string")?.get("find")?;
                find.call::<LuaValue>(("", pattern.as_str()))?;
                filters.set("pattern", pattern)?;
                has_filters = true;
            }
            "mode" => {
                let mode = String::from_lua(value, lua)?;
                if !MODE_NAMES.contains(&mode.as_str()) {
                    return Err(LuaError::RuntimeError(format!("unknown mode \"{mode}\"")));
                }
                filters.set("mode", mode)?;
                has_filters = true;
            }
            _ => {
                filters.set(key.as_str(), String::from_lua(value, lua)?)?;
                has_filters = true;
            }
        }
    }
    parsed.filters = has_filters.then_some(filters);
    Ok(parsed)
}

fn entry_matches(
    lua: &Lua,
    shared: &RefCell<LuaSharedState>,
    entry: &LuaTable,
    payload: &LuaTable,
) -> bool {
    let Ok(Some(filters)) = entry.get::<Option<LuaTable>>("filters") else {
        return true;
    };
    for pair in filters.pairs::<String, LuaValue>() {
        let Ok((key, want)) = pair else {
            return false;
        };
        let have = payload.get::<LuaValue>(key.as_str()).unwrap_or(LuaNil);
        let matched = match key.as_str() {
            "buf" => BufArg::from_lua(have, lua)
                .ok()
                .zip(i64::from_lua(want, lua).ok())
                .is_some_and(|(have, want)| crate::plugin::lua_value::lua_int(have.0) == want),
            "win" => WinArg::from_lua(have, lua)
                .ok()
                .zip(i64::from_lua(want, lua).ok())
                .is_some_and(|(have, want)| crate::plugin::lua_value::lua_int(have.0) == want),
            "mode" => String::from_lua(want, lua).is_ok_and(|want| shared.borrow().mode == want),
            "pattern" => match (payload.get::<LuaValue>("path").unwrap_or(LuaNil), want) {
                (LuaValue::String(text), LuaValue::String(pattern)) => lua
                    .globals()
                    .get::<LuaTable>("string")
                    .and_then(|string| string.get::<LuaFunction>("find"))
                    .and_then(|find| find.call::<LuaValue>((text, pattern)))
                    .is_ok_and(|found| !found.is_nil()),
                _ => false,
            },
            _ => match (have, want) {
                (LuaValue::String(have), LuaValue::String(want)) => {
                    have.as_bytes() == want.as_bytes()
                }
                _ => false,
            },
        };
        if !matched {
            return false;
        }
    }
    true
}

pub(super) fn ordered_entries(
    lua: &Lua,
    shared: &RefCell<LuaSharedState>,
    list: &LuaTable,
    payload: &LuaTable,
) -> Vec<LuaResult<LuaTable>> {
    let mut entries: Vec<(i64, usize, LuaResult<LuaTable>)> = list
        .sequence_values::<LuaTable>()
        .enumerate()
        .map(|(index, entry)| {
            let priority = entry
                .as_ref()
                .ok()
                .and_then(|table| table.get::<Option<i64>>("priority").ok().flatten())
                .unwrap_or(0);
            (priority, index, entry)
        })
        .collect();
    entries.sort_by_key(|(priority, index, _)| (std::cmp::Reverse(*priority), *index));
    entries
        .into_iter()
        .map(|(_, _, entry)| entry)
        .filter(|entry| match entry {
            Ok(table) => entry_matches(lua, shared, table, payload),
            Err(_) => true,
        })
        .collect()
}

pub(super) fn take_once(lua: &Lua, entry: &LuaTable) {
    let once = entry.get::<Option<bool>>("once").ok().flatten() == Some(true);
    if once {
        if let Ok(slot) = entry.get::<i64>("slot") {
            let _ = LuaHost::remove_slot(lua, slot);
        }
    }
}

pub(super) fn on(
    lua: &Lua,
    shared: &Rc<RefCell<LuaSharedState>>,
    (name, callback, opts): (String, LuaFunction, Option<LuaTable>),
    force_once: bool,
) -> LuaResult<i64> {
    if !is_known_event(&name) {
        return Err(unknown_event(&name));
    }
    let parsed = parse_options(lua, opts.as_ref())?;
    LuaHost::add_handler(lua, shared, name, callback, |entry| {
        entry.set("priority", parsed.priority)?;
        entry.set("once", parsed.once || force_once)?;
        if let Some(group) = &parsed.group {
            entry.set("group", group.as_str())?;
        }
        if let Some(filters) = parsed.filters {
            entry.set("filters", filters)?;
        }
        Ok(())
    })
}

fn off(lua: &Lua, shared: &RefCell<LuaSharedState>, slot: i64) -> LuaResult<()> {
    let owners: LuaTable = lua.globals().get("_rift_slot_plugin")?;
    let owner: Option<String> = owners.get(slot)?;
    let caller = shared.borrow().current_plugin.clone();
    if let (Some(owner), Some(caller)) = (owner, caller) {
        if owner != caller && caller != "user" {
            return Err(LuaError::RuntimeError(format!(
                "slot {slot} belongs to plugin \"{owner}\""
            )));
        }
    }
    LuaHost::remove_slot(lua, slot)
}

fn emit(
    lua: &Lua,
    shared: &RefCell<LuaSharedState>,
    (name, payload): (String, Option<LuaTable>),
) -> LuaResult<()> {
    if name.strip_prefix("User:").is_none_or(str::is_empty) {
        return Err(LuaError::RuntimeError(
            "rift.event.emit: only User:<name> events can be emitted".into(),
        ));
    }
    let ev = lua.create_table()?;
    if let Some(payload) = payload {
        for pair in payload.pairs::<LuaValue, LuaValue>() {
            let (key, value) = pair?;
            ev.set(key, value)?;
        }
    }
    ev.set("name", name.as_str())?;
    deliver(lua, shared, &name, &ev)
}

pub(super) fn deliver(
    lua: &Lua,
    shared: &RefCell<LuaSharedState>,
    name: &str,
    ev: &LuaTable,
) -> LuaResult<()> {
    let handlers: LuaTable = lua.globals().get("_rift_handlers")?;
    let Some(list) = handlers.get::<Option<LuaTable>>(name)? else {
        return Ok(());
    };
    for entry in ordered_entries(lua, shared, &list, ev) {
        let Ok(entry) = entry else {
            continue;
        };
        let plugin = LuaHost::entry_plugin(&entry);
        if shared.borrow().plugin_disabled(plugin.as_deref()) {
            continue;
        }
        let Ok(callback) = entry.get::<LuaFunction>("fn") else {
            continue;
        };
        take_once(lua, &entry);
        let previous = std::mem::replace(&mut shared.borrow_mut().current_plugin, plugin.clone());
        let result = callback.call::<()>(ev.clone());
        shared.borrow_mut().current_plugin = previous;
        if let Err(error) = result {
            shared.borrow_mut().mutations.push(PluginMutation::Notify {
                message: LuaHost::plugin_error(plugin.as_deref(), name, &error),
                level: crate::notification::NotificationType::Error,
            });
        }
    }
    Ok(())
}

fn clear_group(lua: &Lua, owner: Option<&str>, group: &str) -> LuaResult<()> {
    let handlers: LuaTable = lua.globals().get("_rift_handlers")?;
    let mut slots = Vec::new();
    for pair in handlers.pairs::<String, LuaTable>() {
        let (_, list) = pair?;
        for entry in list.sequence_values::<LuaTable>() {
            let entry = entry?;
            let in_group = entry.get::<Option<String>>("group")?.as_deref() == Some(group);
            if in_group && LuaHost::entry_plugin(&entry).as_deref() == owner {
                slots.push(entry.get::<i64>("slot")?);
            }
        }
    }
    for slot in slots {
        LuaHost::remove_slot(lua, slot)?;
    }
    Ok(())
}

fn describe(lua: &Lua, name: &str) -> LuaResult<LuaTable> {
    let table = lua.create_table()?;
    table.set("name", name)?;
    let payload = lua.create_table()?;
    if let Some(spec) = event_spec(name) {
        table.set("delivery", spec.delivery)?;
        table.set("cancelable", spec.cancelable)?;
        table.set("holdable", spec.holdable)?;
        for (index, field) in spec.payload.iter().enumerate() {
            payload.set(index + 1, *field)?;
        }
    } else if name
        .strip_prefix("User:")
        .is_some_and(|rest| !rest.is_empty())
    {
        table.set("delivery", "immediate")?;
        table.set("cancelable", false)?;
        table.set("holdable", false)?;
    } else {
        return Err(unknown_event(name));
    }
    table.set("payload", payload)?;
    Ok(table)
}

pub(super) fn register(
    lua: &Lua,
    api: &LuaTable,
    shared: &Rc<RefCell<LuaSharedState>>,
) -> LuaResult<()> {
    let event = lua.create_table()?;

    let sh = Rc::clone(shared);
    event.set(
        "on",
        lua.create_function(move |lua, args: (String, LuaFunction, Option<LuaTable>)| {
            on(lua, &sh, args, false)
        })?,
    )?;

    let sh = Rc::clone(shared);
    event.set(
        "once",
        lua.create_function(move |lua, args: (String, LuaFunction, Option<LuaTable>)| {
            on(lua, &sh, args, true)
        })?,
    )?;

    let sh = Rc::clone(shared);
    event.set(
        "off",
        lua.create_function(move |lua, slot: i64| off(lua, &sh, slot))?,
    )?;

    let sh = Rc::clone(shared);
    event.set(
        "emit",
        lua.create_function(move |lua, args: (String, Option<LuaTable>)| emit(lua, &sh, args))?,
    )?;

    let sh = Rc::clone(shared);
    event.set(
        "group",
        lua.create_function(move |lua, name: String| {
            let owner = sh.borrow().current_plugin.clone();
            let group = lua.create_table()?;
            for method in ["clear", "del"] {
                let owner = owner.clone();
                let name = name.clone();
                group.set(
                    method,
                    lua.create_function(move |lua, ()| clear_group(lua, owner.as_deref(), &name))?,
                )?;
            }
            Ok(group)
        })?,
    )?;

    event.set(
        "names",
        lua.create_function(|lua, ()| {
            let mut names: Vec<&'static str> = event_specs().iter().map(|spec| spec.name).collect();
            names.sort_unstable();
            lua.create_sequence_from(names)
        })?,
    )?;

    event.set(
        "describe",
        lua.create_function(|lua, name: String| describe(lua, &name))?,
    )?;

    api.set("event", event)
}
