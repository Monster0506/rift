use super::{LuaHost, LuaSharedState};
use crate::plugin::lua_value::{interned, lua_int};
use crate::time::Instant;
use mlua::prelude::*;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::time::Duration;

type Shared = Rc<RefCell<LuaSharedState>>;

const MIN_INTERVAL: Duration = Duration::from_millis(1);
const TIMER_QUOTA: usize = 64;
const REGISTRY_KEY: &str = "rift.timer_handles";

struct Timer {
    interval: Option<Duration>,
    callback: LuaFunction,
    plugin: Option<Rc<str>>,
}

#[derive(Default)]
pub(super) struct Timers {
    next_id: u64,
    queue: BTreeMap<(Instant, u64), Timer>,
    deadlines: HashMap<u64, Instant>,
}

impl Timers {
    fn insert(&mut self, deadline: Instant, timer: Timer) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        self.schedule(id, deadline, timer);
        id
    }

    fn schedule(&mut self, id: u64, deadline: Instant, timer: Timer) {
        self.deadlines.insert(id, deadline);
        self.queue.insert((deadline, id), timer);
    }

    fn remove(&mut self, id: u64) -> Option<Timer> {
        let deadline = self.deadlines.remove(&id)?;
        self.queue.remove(&(deadline, id))
    }

    pub(super) fn remove_owned(&mut self, plugin: &str) {
        let deadlines = &mut self.deadlines;
        self.queue.retain(|(_, id), timer| {
            let owned = timer.plugin.as_deref() == Some(plugin);
            if owned {
                deadlines.remove(id);
            }
            !owned
        });
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.queue
            .first_key_value()
            .map(|(&(deadline, _), _)| deadline)
    }

    fn due(&self, now: Instant) -> Vec<u64> {
        self.queue
            .range(..=(now, u64::MAX))
            .map(|(&(_, id), _)| id)
            .collect()
    }

    fn take(&mut self, id: u64, now: Instant) -> Option<(LuaFunction, Option<Rc<str>>)> {
        let deadline = self.deadlines.remove(&id)?;
        let timer = self.queue.remove(&(deadline, id))?;
        let fired = (timer.callback.clone(), timer.plugin.clone());
        if let Some(interval) = timer.interval {
            let next = deadline
                .checked_add(interval)
                .filter(|next| *next > now)
                .or_else(|| now.checked_add(interval));
            if let Some(next) = next {
                self.schedule(id, next, timer);
            }
        }
        Some(fired)
    }

    fn owners(&self) -> BTreeMap<&str, usize> {
        let mut owners = BTreeMap::new();
        for plugin in self
            .queue
            .values()
            .filter_map(|timer| timer.plugin.as_deref())
        {
            *owners.entry(plugin).or_default() += 1;
        }
        owners
    }

    fn contains(&self, id: u64) -> bool {
        self.deadlines.contains_key(&id)
    }

    fn ids(&self) -> Vec<u64> {
        let mut ids: Vec<u64> = self.deadlines.keys().copied().collect();
        ids.sort_unstable();
        ids
    }

    fn owned_count(&self, plugin: Option<&str>) -> usize {
        self.queue
            .values()
            .filter(|timer| timer.plugin.as_deref() == plugin)
            .count()
    }
}

fn schedule(
    shared: &RefCell<LuaSharedState>,
    delay: Duration,
    interval: Option<Duration>,
    callback: LuaFunction,
) -> LuaResult<u64> {
    let deadline = Instant::now()
        .checked_add(delay)
        .ok_or_else(|| LuaError::RuntimeError("timer delay is too large".into()))?;
    let mut s = shared.borrow_mut();
    let plugin = s.current_plugin.as_deref().map(Rc::from);
    Ok(s.timers.insert(
        deadline,
        Timer {
            interval,
            callback,
            plugin,
        },
    ))
}

struct TimerHandle {
    id: u64,
}

impl mlua::UserData for TimerHandle {
    fn add_fields<F: mlua::UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("id", |_, this| Ok(lua_int(this.id)));
    }

    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("stop", |lua, this, ()| {
            Ok(shared_state(lua)?
                .borrow_mut()
                .timers
                .remove(this.id)
                .is_some())
        });
        methods.add_method("is_valid", |lua, this, ()| {
            Ok(shared_state(lua)?.borrow().timers.contains(this.id))
        });
        methods.add_meta_method(LuaMetaMethod::ToString, |_, this, ()| {
            Ok(format!("timer:{}", this.id))
        });
    }
}

pub(super) fn shared_state(lua: &Lua) -> LuaResult<Shared> {
    lua.app_data_ref::<Shared>()
        .map(|shared| Rc::clone(&shared))
        .ok_or_else(|| LuaError::RuntimeError("plugin state unavailable".into()))
}

fn timer_value(lua: &Lua, id: u64) -> LuaResult<LuaAnyUserData> {
    interned(lua, REGISTRY_KEY, id, || TimerHandle { id })
}

fn start_timer(
    shared: &RefCell<LuaSharedState>,
    ms: u64,
    repeat: bool,
    callback: LuaFunction,
) -> LuaResult<u64> {
    let delay = Duration::from_millis(ms);
    if repeat {
        let interval = delay.max(MIN_INTERVAL);
        schedule(shared, interval, Some(interval), callback)
    } else {
        schedule(shared, delay, None, callback)
    }
}

fn repeat_opt(opts: Option<&LuaTable>) -> LuaResult<bool> {
    match opts {
        Some(opts) => Ok(opts.get::<Option<bool>>("repeat")?.unwrap_or(false)),
        None => Ok(false),
    }
}

fn create_handle(
    lua: &Lua,
    shared: &RefCell<LuaSharedState>,
    ms: u64,
    callback: LuaFunction,
    opts: Option<&LuaTable>,
) -> LuaResult<LuaAnyUserData> {
    if let Some(opts) = opts {
        if opts.get::<Option<bool>>("no_undo_group")?.unwrap_or(false) {
            return Err(LuaError::RuntimeError(
                "timer option no_undo_group is not supported yet".into(),
            ));
        }
    }
    let repeat = repeat_opt(opts)?;
    {
        let state = shared.borrow();
        if state.timers.owned_count(state.current_plugin.as_deref()) >= TIMER_QUOTA {
            return Err(LuaError::RuntimeError(format!(
                "timer quota exceeded ({TIMER_QUOTA} per plugin)"
            )));
        }
    }
    timer_value(lua, start_timer(shared, ms, repeat, callback)?)
}

pub(super) fn register(lua: &Lua, api: &LuaTable, shared: &Shared) -> LuaResult<()> {
    let sh = Rc::clone(shared);
    api.set(
        "defer",
        lua.create_function(move |_, callback: LuaFunction| {
            schedule(&sh, Duration::ZERO, None, callback)
        })?,
    )?;

    let sh = Rc::clone(shared);
    let flat = lua.create_function(
        move |_, (ms, callback, opts): (u64, LuaFunction, Option<LuaTable>)| {
            let repeat = repeat_opt(opts.as_ref())?;
            start_timer(&sh, ms, repeat, callback)
        },
    )?;
    let timer = lua.create_table()?;
    let sh = Rc::clone(shared);
    timer.set(
        "start",
        lua.create_function(
            move |lua, (ms, callback, opts): (u64, LuaFunction, Option<LuaTable>)| {
                create_handle(lua, &sh, ms, callback, opts.as_ref())
            },
        )?,
    )?;
    let sh = Rc::clone(shared);
    timer.set(
        "list",
        lua.create_function(move |lua, ()| {
            let ids = sh.borrow().timers.ids();
            let handles = lua.create_table()?;
            for id in ids {
                handles.push(timer_value(lua, id)?)?;
            }
            Ok(handles)
        })?,
    )?;
    let meta = lua.create_table()?;
    meta.set(
        "__call",
        lua.create_function(move |_, (_, args): (LuaValue, LuaMultiValue)| flat.call::<u64>(args))?,
    )?;
    timer.set_metatable(Some(meta))?;
    api.set("timer", timer)?;

    let sh = Rc::clone(shared);
    api.set(
        "timer_stop",
        lua.create_function(move |_, id: u64| Ok(sh.borrow_mut().timers.remove(id).is_some()))?,
    )?;

    let sh = Rc::clone(shared);
    lua.globals().set(
        "_rift_plugin_timers",
        lua.create_function(move |lua, ()| {
            let counts = lua.create_table()?;
            for (plugin, count) in sh.borrow().timers.owners() {
                counts.set(plugin, count)?;
            }
            Ok(counts)
        })?,
    )
}

impl LuaHost {
    pub(in crate::plugin) fn next_timer_deadline(&self) -> Option<Instant> {
        self.shared.borrow().timers.next_deadline()
    }

    pub(in crate::plugin) fn fire_due_timers(&self, now: Instant) -> bool {
        let due = self.shared.borrow().timers.due(now);
        let mut fired = false;
        for id in due {
            let Some((callback, plugin)) = self.shared.borrow_mut().timers.take(id, now) else {
                continue;
            };
            let plugin = plugin.as_deref();
            if self.is_disabled(plugin) {
                continue;
            }
            fired = true;
            if let Err(error) = self.call_plugin(plugin, Self::AUTO_DISPATCH_BUDGET, || {
                callback.call::<()>(())
            }) {
                self.report_error(plugin, "timer", &error);
            }
        }
        fired
    }
}
