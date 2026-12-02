use super::handles_api::BufArg;
use super::windows_api::WinArg;
use super::{LuaHost, LuaSharedState, SYNC_EVENT_BUDGET};
use crate::document::DocumentId;
use crate::notification::NotificationType;
use crate::plugin::events::{event_spec, event_specs, EventPayload, SaveDecision, SaveHold};
use crate::plugin::PluginMutation;
use mlua::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

const OPTION_KEYS: [&str; 11] = [
    "buf", "win", "pattern", "filetype", "kind", "name", "mode", "group", "once", "priority",
    "source",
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
    if name == "TextChanged" {
        crate::document::ops::set_recording_text_changes(true);
    }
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
        table.set("delivery", "sync")?;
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

    lua.set_app_data(HandlerCounts::default());
    api.set("event", event)
}

#[derive(Default)]
struct HandlerCounts(std::collections::HashMap<String, usize>);

pub(super) fn handler_added(lua: &Lua, event: &str) {
    if let Some(mut counts) = lua.app_data_mut::<HandlerCounts>() {
        *counts.0.entry(event.to_owned()).or_default() += 1;
    }
}

pub(super) fn handler_removed(lua: &Lua, event: &str) {
    if let Some(mut counts) = lua.app_data_mut::<HandlerCounts>() {
        if let Some(count) = counts.0.get_mut(event) {
            *count = count.saturating_sub(1);
        }
    }
}

#[derive(Default)]
struct DecisionReply {
    decision: SaveDecision,
    path: Option<String>,
}

struct ActiveDecision {
    event: LuaTable,
    reply: DecisionReply,
}

impl DecisionReply {
    fn into_decision(self) -> SaveDecision {
        let Some(path) = self.path else {
            return self.decision;
        };
        let hold = match self.decision {
            SaveDecision::Proceed => None,
            SaveDecision::Hold(hold) => Some(hold),
            decision => return decision,
        };
        SaveDecision::Redirect {
            path: path.into(),
            hold,
        }
    }

    fn apply(&mut self, reply: Self) {
        if !matches!(reply.decision, SaveDecision::Proceed) {
            self.decision = reply.decision;
        }
        if reply.path.is_some() {
            self.path = reply.path;
        }
    }
}

fn set_save_path(value: LuaValue, requested: &RefCell<Option<ActiveDecision>>) -> LuaResult<()> {
    let mut requested = requested.borrow_mut();
    let Some(ActiveDecision { event, reply }) = requested.as_mut() else {
        return Err(LuaError::RuntimeError(
            "BufSavePre.set_path can only be called from its handler".into(),
        ));
    };
    let LuaValue::String(value) = value else {
        return Err(LuaError::RuntimeError(
            "BufSavePre.set_path expects a path string".into(),
        ));
    };
    let path = value.to_str()?;
    if path.is_empty() || path.contains('\0') {
        return Err(LuaError::RuntimeError(
            "BufSavePre.set_path expects a non-empty path without NUL bytes".into(),
        ));
    }
    let path = path.to_string();
    event.raw_set("path", value)?;
    reply.path = Some(path);
    Ok(())
}

impl LuaHost {
    pub(in crate::plugin) fn has_handlers(&self, name: &str) -> bool {
        self.lua
            .app_data_ref::<HandlerCounts>()
            .is_some_and(|counts| counts.0.get(name).is_some_and(|count| *count > 0))
    }

    #[must_use]
    pub(in crate::plugin) fn dispatch_event(&self, event: &EventPayload) -> Vec<String> {
        self.release_save_holds(event);
        self.dispatch_event_impl(event, None)
    }

    #[must_use]
    pub(in crate::plugin) fn dispatch_decision(
        &self,
        event: &EventPayload,
    ) -> (Vec<String>, SaveDecision) {
        if let EventPayload::BufSavePre { buf, .. } = event {
            self.revoke_save_hold(*buf);
        }
        let mut reply = DecisionReply::default();
        let errors = self.dispatch_event_impl(event, Some(&mut reply));
        (errors, reply.into_decision())
    }

    pub(in crate::plugin) fn release_save_holds(&self, event: &EventPayload) {
        if matches!(event, EventPayload::EditorQuit) {
            for (_, (_, request)) in self.shared.borrow_mut().save_holds.drain() {
                request.revoke();
            }
        }
    }

    pub(in crate::plugin) fn revoke_save_hold(&self, buf: DocumentId) {
        if let Some((_, request)) = self.shared.borrow_mut().save_holds.remove(&buf) {
            request.revoke();
        }
    }

    fn report_sync_budget(&self, event: &str, plugin: Option<&str>, skipped: usize) {
        self.shared
            .borrow_mut()
            .mutations
            .push(PluginMutation::Notify {
                message: Self::plugin_error(
                    plugin,
                    event,
                    &format_args!(
                    "used up the {} ms sync event budget; skipped {skipped} remaining handler(s)",
                    SYNC_EVENT_BUDGET.as_millis()
                ),
                ),
                level: NotificationType::Warning,
            });
    }

    fn dispatch_event_impl(
        &self,
        event: &EventPayload,
        mut decision: Option<&mut DecisionReply>,
    ) -> Vec<String> {
        let name = event.name();
        let Ok(handlers) = self.lua.globals().get::<LuaTable>("_rift_handlers") else {
            return Vec::new();
        };
        let Ok(Some(list)) = handlers.get::<Option<LuaTable>>(name) else {
            return Vec::new();
        };
        let payload = match event.to_lua_table(&self.lua) {
            Ok(table) => table,
            Err(error) => return vec![format!("failed to build event table for {name}: {error}")],
        };
        let snapshot = ordered_entries(&self.lua, &self.shared, &list, &payload);
        let budget_end = event_spec(name)
            .filter(|spec| spec.delivery == "sync")
            .map(|_| std::time::Instant::now() + SYNC_EVENT_BUDGET);
        let total = snapshot.len();
        let mut last_plugin: Option<String> = None;
        let mut errors = Vec::new();
        for (index, entry) in snapshot.into_iter().enumerate() {
            if budget_end.is_some_and(|end| std::time::Instant::now() >= end) {
                self.report_sync_budget(name, last_plugin.as_deref(), total - index);
                break;
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    errors.push(Self::plugin_error(
                        None,
                        name,
                        &format_args!("bad handler: {error}"),
                    ));
                    continue;
                }
            };
            let plugin = Self::entry_plugin(&entry);
            if self.is_disabled(plugin.as_deref()) {
                continue;
            }
            let Ok(callback) = entry.get::<LuaFunction>("fn") else {
                errors.push(Self::plugin_error(
                    plugin.as_deref(),
                    name,
                    &"bad handler entry",
                ));
                continue;
            };
            let result = match decision.as_deref_mut() {
                Some(decision) => entry.get::<i64>("slot").and_then(|slot| {
                    self.call_decision_handler(event, slot, plugin.as_deref(), &callback, decision)
                }),
                None => self.call_plugin(plugin.as_deref(), Self::AUTO_DISPATCH_BUDGET, || {
                    callback.call::<()>(payload.clone())
                }),
            };
            take_once(&self.lua, &entry);
            if let Err(error) = result {
                errors.push(Self::plugin_error(plugin.as_deref(), name, &error));
            }
            last_plugin = plugin;
        }
        errors
    }

    fn call_decision_handler(
        &self,
        event: &EventPayload,
        slot: i64,
        plugin: Option<&str>,
        callback: &LuaFunction,
        prior: &mut DecisionReply,
    ) -> LuaResult<()> {
        let holdable = match event {
            EventPayload::BufSavePre { buf, .. } => Some(*buf),
            _ => None,
        };
        let cancelled = matches!(prior.decision, SaveDecision::Cancel(_));
        let can_hold =
            !cancelled && !matches!(&prior.decision, SaveDecision::Hold(hold) if hold.is_held());
        let ev = event.to_lua_table(&self.lua)?;
        if let Some(path) = prior.path.as_deref() {
            ev.set("path", path)?;
        }
        ev.set("cancelled", cancelled)?;
        let requested = Rc::new(RefCell::new(None));
        let cancel = Rc::clone(&requested);
        ev.set(
            "cancel",
            self.lua.create_function(move |_, reason: Option<String>| {
                let mut cancel = cancel.borrow_mut();
                let Some(ActiveDecision { event, reply }) = cancel.as_mut() else {
                    return Ok(false);
                };
                if matches!(reply.decision, SaveDecision::Cancel(_)) {
                    return Ok(false);
                }
                reply.decision = SaveDecision::Cancel(reason);
                event.raw_set("cancelled", true)?;
                Ok(true)
            })?,
        )?;
        if let Some(buf) = holdable {
            let path = Rc::clone(&requested);
            ev.set(
                "set_path",
                self.lua
                    .create_function(move |_, value| set_save_path(value, &path))?,
            )?;
            let hold = Rc::clone(&requested);
            let shared = Rc::clone(&self.shared);
            let owner = plugin.map(str::to_owned);
            ev.set(
                "hold",
                self.lua.create_function(move |lua, ()| {
                    let mut requested = hold.borrow_mut();
                    let Some(ActiveDecision { reply, .. }) = requested.as_mut() else {
                        return Ok(None);
                    };
                    if !can_hold || !matches!(reply.decision, SaveDecision::Proceed) {
                        return Ok(None);
                    }
                    let slots: LuaTable = lua.globals().get("_rift_slot_events")?;
                    if !slots.contains_key(slot)? {
                        return Ok(None);
                    }
                    let (hold, request) = SaveHold::new(buf);
                    let continuation = request.clone();
                    let shared_resume = Rc::clone(&shared);
                    let resume = lua.create_function(move |_, ()| {
                        if !continuation.queue_resume() {
                            return Ok(false);
                        }
                        shared_resume
                            .borrow_mut()
                            .mutations
                            .push(PluginMutation::ResumeSave {
                                request: continuation.clone(),
                            });
                        Ok(true)
                    })?;
                    shared
                        .borrow_mut()
                        .save_holds
                        .insert(buf, (owner.clone(), request));
                    reply.decision = SaveDecision::Hold(hold);
                    Ok(Some(resume))
                })?,
            )?;
        }
        *requested.borrow_mut() = Some(ActiveDecision {
            event: ev.clone(),
            reply: DecisionReply::default(),
        });

        let result = self.call_plugin(plugin, Self::AUTO_DISPATCH_BUDGET, || {
            callback.call::<()>(ev)
        });
        let reply = requested.borrow_mut().take();
        if let (Ok(()), Some(active)) = (&result, reply) {
            prior.apply(active.reply);
        }
        result
    }
}
