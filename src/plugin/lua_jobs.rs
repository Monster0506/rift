use super::{LuaHost, LuaSharedState, NEXT_JOB_ID};
use crate::job_manager::jobs::plugin_process::{JobCommand, JobSpec};
use crate::plugin::PluginMutation;
use mlua::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::Ordering;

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
