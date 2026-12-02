use super::prompts_api::reject_unknown;
use super::{prompts_api, status_api, LuaHost, LuaSharedState};
use crate::notification::{JobEventKind, MessageEntry};
use crate::plugin::lua_value::lua_int;
use crate::plugin::ui::{entry_level, level_name, parse_level, MessageQuery};
use crate::plugin::PluginMutation;
use mlua::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

type Shared = Rc<RefCell<LuaSharedState>>;

fn error(message: impl Into<String>) -> LuaError {
    LuaError::RuntimeError(message.into())
}

fn parse_query(opts: Option<&LuaTable>) -> LuaResult<MessageQuery> {
    const WHAT: &str = "rift.ui.messages";
    let mut query = MessageQuery {
        include_jobs: true,
        ..MessageQuery::default()
    };
    let Some(opts) = opts else {
        return Ok(query);
    };
    reject_unknown(opts, WHAT, &["limit", "level", "jobs"])?;
    if let Some(limit) = opts.get::<Option<i64>>("limit")? {
        query.limit = Some(
            usize::try_from(limit)
                .map_err(|_| error(format!("{WHAT}: limit must not be negative")))?,
        );
    }
    if let Some(name) = opts.get::<Option<String>>("level")? {
        query.level = Some(parse_level(&name).ok_or_else(|| {
            error(format!(
                "{WHAT}: unknown level \"{name}\"; expected info, warn, error or success"
            ))
        })?);
    }
    if let Some(jobs) = opts.get::<Option<bool>>("jobs")? {
        query.include_jobs = jobs;
    }
    Ok(query)
}

fn request_messages(
    lua: &Lua,
    shared: &Shared,
    opts: Option<&LuaTable>,
    callback: LuaFunction,
) -> LuaResult<()> {
    let query = parse_query(opts)?;
    let mut state = shared.borrow_mut();
    if !state.is_active {
        return Err(error("rift.ui.messages: plugin generation is retired"));
    }
    let owner = state.current_plugin.clone();
    let callback = lua.create_registry_value(callback)?;
    state.mutations.push(PluginMutation::UiMessages {
        callback,
        owner,
        query,
    });
    Ok(())
}

fn entry_table(lua: &Lua, entry: &MessageEntry) -> LuaResult<LuaTable> {
    let table = lua.create_table()?;
    let seconds = entry
        .time()
        .duration_since(crate::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    table.set("time", lua_int(seconds))?;
    table.set("level", level_name(entry_level(entry)))?;
    match entry {
        MessageEntry::Notification { message, .. } => {
            table.set("kind", "notification")?;
            table.set("message", message.as_str())?;
        }
        MessageEntry::JobEvent {
            job_id,
            kind,
            silent,
            message,
            ..
        } => {
            table.set("kind", "job")?;
            table.set("message", message.as_str())?;
            table.set("job", lua_int(*job_id))?;
            table.set("silent", *silent)?;
            let event = match kind {
                JobEventKind::Started => "started",
                JobEventKind::Progress(percent) => {
                    table.set("progress", *percent)?;
                    "progress"
                }
                JobEventKind::Finished => "finished",
                JobEventKind::Error => "error",
                JobEventKind::Cancelled => "cancelled",
            };
            table.set("event", event)?;
        }
    }
    Ok(table)
}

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
    let sh = Rc::clone(shared);
    ui.set(
        "messages",
        lua.create_function(
            move |lua, (opts, callback): (Option<LuaTable>, LuaFunction)| {
                request_messages(lua, &sh, opts.as_ref(), callback)
            },
        )?,
    )?;
    prompts_api::register(lua, api, &ui, shared)?;
    status_api::register(lua, &ui, shared)?;
    api.set("ui", ui)
}

impl LuaHost {
    pub(in crate::plugin) fn complete_messages(
        &self,
        callback: &mlua::RegistryKey,
        owner: Option<&str>,
        entries: &[MessageEntry],
    ) {
        if self.is_disabled(owner) {
            return;
        }
        let outcome = self.call_plugin(owner, Self::AUTO_DISPATCH_BUDGET, || {
            let callback: LuaFunction = self.lua.registry_value(callback)?;
            let list = self.lua.create_table_with_capacity(entries.len(), 0)?;
            for (index, entry) in entries.iter().enumerate() {
                list.raw_set(index + 1, entry_table(&self.lua, entry)?)?;
            }
            callback.call::<()>((LuaNil, list))
        });
        if let Err(failure) = outcome {
            self.report_error(owner, "rift.ui.messages", &failure);
        }
    }
}
