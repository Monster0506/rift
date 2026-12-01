use super::timer_api::shared_state;
use super::{LuaHost, LuaSharedState, NEXT_JOB_ID};
use crate::job_manager::jobs::plugin_process::{JobCommand, JobSpec};
use crate::plugin::lua_value::{interned, lua_int};
use crate::plugin::PluginMutation;
use mlua::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::Ordering;

const JOB_QUOTA: usize = 16;
const REGISTRY_KEY: &str = "rift.job_handles";

impl LuaHost {
    pub(super) fn register_jobs(
        lua: &Lua,
        api: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        let job = lua.create_table()?;
        let sh = Rc::clone(shared);
        job.set(
            "start",
            lua.create_function(move |lua, opts: LuaTable| {
                let program: String = opts.get("cmd")?;
                let args: Option<Vec<String>> = opts.get("args")?;
                let command = JobCommand::Program {
                    program,
                    args: args.unwrap_or_default(),
                };
                Self::start_job(lua, &sh, command, &opts)
            })?,
        )?;
        let sh = Rc::clone(shared);
        job.set(
            "shell",
            lua.create_function(move |lua, (line, opts): (String, Option<LuaTable>)| {
                let opts = match opts {
                    Some(opts) => opts,
                    None => lua.create_table()?,
                };
                Self::start_job(lua, &sh, JobCommand::Shell(line), &opts)
            })?,
        )?;
        let sh = Rc::clone(shared);
        job.set(
            "send",
            lua.create_function(move |lua, (id, data): (u64, LuaString)| {
                let data = data.as_bytes().to_vec();
                Self::queue_job_control(lua, &sh, id, PluginMutation::JobInput { id, data })
            })?,
        )?;
        let sh = Rc::clone(shared);
        job.set(
            "close_stdin",
            lua.create_function(move |lua, id: u64| {
                Self::queue_job_control(lua, &sh, id, PluginMutation::JobCloseStdin(id))
            })?,
        )?;
        let sh = Rc::clone(shared);
        job.set(
            "stop",
            lua.create_function(move |lua, id: u64| {
                Self::queue_job_control(lua, &sh, id, PluginMutation::StopJob(id))
            })?,
        )?;
        let sh = Rc::clone(shared);
        job.set(
            "spawn",
            lua.create_function(move |lua, opts: LuaTable| {
                let program = opts.get::<Option<String>>("cmd")?.ok_or_else(|| {
                    LuaError::RuntimeError("rift.job.spawn: cmd is required".into())
                })?;
                let args: Option<Vec<String>> = opts.get("args")?;
                let command = JobCommand::Program {
                    program,
                    args: args.unwrap_or_default(),
                };
                Self::spawn_handle(lua, &sh, command, &opts)
            })?,
        )?;
        let sh = Rc::clone(shared);
        job.set(
            "exec",
            lua.create_function(move |lua, (line, opts): (String, Option<LuaTable>)| {
                let opts = match opts {
                    Some(opts) => opts,
                    None => lua.create_table()?,
                };
                Self::spawn_handle(lua, &sh, JobCommand::Shell(line), &opts)
            })?,
        )?;
        job.set("list", lua.create_function(|lua, ()| list_jobs(lua))?)?;
        api.set("job", job)
    }

    fn start_job(
        lua: &Lua,
        shared: &RefCell<LuaSharedState>,
        command: JobCommand,
        opts: &LuaTable,
    ) -> LuaResult<u64> {
        let cwd: Option<String> = opts.get("cwd")?;
        let env = match opts.get::<Option<LuaTable>>("env")? {
            Some(env) => env.pairs::<String, String>().collect::<LuaResult<_>>()?,
            None => Vec::new(),
        };
        let entry = lua.create_table()?;
        for field in ["on_stdout", "on_stderr", "on_exit"] {
            entry.set(field, opts.get::<Option<LuaFunction>>(field)?)?;
        }
        match &command {
            JobCommand::Program { program, args } => {
                entry.set("cmd", program.as_str())?;
                entry.set("args", args.clone())?;
                entry.set("shell", false)?;
            }
            JobCommand::Shell(line) => {
                entry.set("cmd", line.as_str())?;
                entry.set("shell", true)?;
            }
        }
        entry.set("cwd", cwd.as_deref())?;
        entry.set("plugin", shared.borrow().current_plugin.as_deref())?;
        let id = NEXT_JOB_ID.fetch_add(1, Ordering::Relaxed);
        lua.globals()
            .get::<LuaTable>("_rift_jobs")?
            .set(id, entry)?;
        shared
            .borrow_mut()
            .mutations
            .push(PluginMutation::StartJob {
                id,
                spec: JobSpec { command, cwd, env },
            });
        Ok(id)
    }

    fn queue_job_control(
        lua: &Lua,
        shared: &RefCell<LuaSharedState>,
        id: u64,
        mutation: PluginMutation,
    ) -> LuaResult<bool> {
        let jobs: LuaTable = lua.globals().get("_rift_jobs")?;
        if !jobs.contains_key(id)? {
            return Ok(false);
        }
        shared.borrow_mut().mutations.push(mutation);
        Ok(true)
    }

    pub(super) fn stop_plugin_jobs(
        lua: &Lua,
        shared: &RefCell<LuaSharedState>,
        owner: &str,
    ) -> LuaResult<()> {
        let jobs: LuaTable = lua.globals().get("_rift_jobs")?;
        let job_ids: Vec<u64> = jobs
            .pairs::<u64, LuaTable>()
            .filter_map(Result::ok)
            .filter(|(_, entry)| Self::entry_plugin(entry).as_deref() == Some(owner))
            .map(|(id, _)| id)
            .collect();
        for id in job_ids {
            jobs.set(id, LuaNil)?;
            shared
                .borrow_mut()
                .mutations
                .push(PluginMutation::StopJob(id));
        }
        Ok(())
    }
}

struct JobHandle {
    id: u64,
}

impl mlua::UserData for JobHandle {
    fn add_fields<F: mlua::UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("id", |_, this| Ok(lua_int(this.id)));
    }

    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("send", |lua, this, data: LuaString| {
            let id = this.id;
            let data = data.as_bytes().to_vec();
            control(lua, id, PluginMutation::JobInput { id, data })
        });
        methods.add_method("close_stdin", |lua, this, ()| {
            control(lua, this.id, PluginMutation::JobCloseStdin(this.id))
        });
        methods.add_method("stop", |lua, this, ()| {
            control(lua, this.id, PluginMutation::StopJob(this.id))
        });
        methods.add_method("is_valid", |lua, this, ()| {
            let jobs: LuaTable = lua.globals().get("_rift_jobs")?;
            jobs.contains_key(this.id)
        });
        methods.add_method("info", |lua, this, ()| job_info(lua, this.id));
        methods.add_meta_method(LuaMetaMethod::ToString, |_, this, ()| {
            Ok(format!("job:{}", this.id))
        });
    }
}

fn control(lua: &Lua, id: u64, mutation: PluginMutation) -> LuaResult<bool> {
    let shared = shared_state(lua)?;
    LuaHost::queue_job_control(lua, &shared, id, mutation)
}

fn job_value(lua: &Lua, id: u64) -> LuaResult<LuaAnyUserData> {
    interned(lua, REGISTRY_KEY, id, || JobHandle { id })
}

fn job_info(lua: &Lua, id: u64) -> LuaResult<Option<LuaTable>> {
    let jobs: LuaTable = lua.globals().get("_rift_jobs")?;
    let Some(entry) = jobs.get::<Option<LuaTable>>(id)? else {
        return Ok(None);
    };
    let info = lua.create_table()?;
    info.set("id", lua_int(id))?;
    for field in ["cmd", "shell", "cwd", "plugin"] {
        info.set(field, entry.get::<LuaValue>(field)?)?;
    }
    if let Some(args) = entry.get::<Option<Vec<String>>>("args")? {
        info.set("args", lua.create_sequence_from(args)?)?;
    }
    Ok(Some(info))
}

fn list_jobs(lua: &Lua) -> LuaResult<LuaTable> {
    let jobs: LuaTable = lua.globals().get("_rift_jobs")?;
    let mut ids: Vec<u64> = jobs
        .pairs::<u64, LuaValue>()
        .filter_map(|pair| pair.ok().map(|(id, _)| id))
        .collect();
    ids.sort_unstable();
    let handles = lua.create_table()?;
    for id in ids {
        handles.push(job_value(lua, id)?)?;
    }
    Ok(handles)
}

impl LuaHost {
    fn spawn_handle(
        lua: &Lua,
        shared: &RefCell<LuaSharedState>,
        command: JobCommand,
        opts: &LuaTable,
    ) -> LuaResult<LuaAnyUserData> {
        if opts.get::<Option<bool>>("no_undo_group")?.unwrap_or(false) {
            return Err(LuaError::RuntimeError(
                "job option no_undo_group is not supported yet".into(),
            ));
        }
        let owner = shared.borrow().current_plugin.clone();
        let jobs: LuaTable = lua.globals().get("_rift_jobs")?;
        let running = jobs
            .pairs::<LuaValue, LuaTable>()
            .filter_map(Result::ok)
            .filter(|(_, entry)| Self::entry_plugin(entry) == owner)
            .count();
        if running >= JOB_QUOTA {
            return Err(LuaError::RuntimeError(format!(
                "job quota exceeded ({JOB_QUOTA} per plugin)"
            )));
        }
        let id = Self::start_job(lua, shared, command, opts)?;
        job_value(lua, id)
    }
}
