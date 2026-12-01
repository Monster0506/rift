use super::services_tests::{exec_err, exec_ok, load_as, make_host};
use super::*;
use crate::job_manager::jobs::plugin_process::{JobCommand, JobSpec};

fn started_jobs(host: &LuaHost) -> Vec<(u64, JobSpec)> {
    host.drain_mutations()
        .into_iter()
        .filter_map(|m| match m {
            PluginMutation::StartJob { id, spec } => Some((id, spec)),
            _ => None,
        })
        .collect()
}

fn job_id(host: &LuaHost, global: &str) -> u64 {
    host.lua
        .load(format!("return {global}.id"))
        .eval()
        .expect("job id")
}

#[test]
fn job_spawn_returns_a_handle_that_describes_the_queued_job() {
    let host = make_host();
    exec_ok(
        &host,
        "_G.j = rift.job.spawn{ cmd = 'tool', args = { 'a', 'b' }, cwd = 'work', env = { K = 'V' } }
         assert(_G.j:is_valid())
         assert(tostring(_G.j) == 'job:' .. _G.j.id)
         assert(rift.job.list()[1] == _G.j)
         local info = _G.j:info()
         assert(info.id == _G.j.id and info.cmd == 'tool' and info.shell == false and info.cwd == 'work')
         assert(#info.args == 2 and info.args[2] == 'b')",
    );
    let started = started_jobs(&host);
    assert_eq!(started.len(), 1);
    assert_eq!(started[0].0, job_id(&host, "_G.j"));
    assert_eq!(
        started[0].1,
        JobSpec {
            command: JobCommand::Program {
                program: "tool".into(),
                args: vec!["a".into(), "b".into()],
            },
            cwd: Some("work".into()),
            env: vec![("K".into(), "V".into())],
        }
    );
}

#[test]
fn job_exec_queues_a_shell_command() {
    let host = make_host();
    exec_ok(
        &host,
        "_G.j = rift.job.exec('echo hi | cat')
         local info = _G.j:info()
         assert(info.shell == true and info.cmd == 'echo hi | cat' and info.args == nil)",
    );
    let started = started_jobs(&host);
    assert_eq!(
        started[0].1.command,
        JobCommand::Shell("echo hi | cat".into())
    );
}

#[test]
fn job_handle_methods_queue_control_until_the_job_exits() {
    let host = make_host();
    exec_ok(
        &host,
        "_G.j = rift.job.spawn{ cmd = 'tool' }
         assert(_G.j:send('in\\0put') == true)
         assert(_G.j:close_stdin() == true)
         assert(_G.j:stop() == true)",
    );
    let id = job_id(&host, "_G.j");
    let mutations = host.drain_mutations();
    assert!(
        mutations.iter().any(|m| matches!(
            m,
            PluginMutation::JobInput { id: target, data } if *target == id && data == b"in\0put"
        )),
        "{mutations:?}"
    );
    assert!(mutations
        .iter()
        .any(|m| matches!(m, PluginMutation::JobCloseStdin(target) if *target == id)));
    assert!(mutations
        .iter()
        .any(|m| matches!(m, PluginMutation::StopJob(target) if *target == id)));

    host.deliver_job_event(id, PluginJobEvent::Exit(0));
    exec_ok(
        &host,
        "assert(not _G.j:is_valid())
         assert(_G.j:stop() == false and _G.j:send('x') == false and _G.j:close_stdin() == false)
         assert(_G.j:info() == nil)
         assert(#rift.job.list() == 0)",
    );
    assert!(host.drain_mutations().is_empty());
}

#[test]
fn job_spawn_rejects_misuse() {
    let host = make_host();
    assert!(exec_err(&host, "rift.job.spawn{ args = {} }").contains("cmd is required"));
    assert!(
        exec_err(&host, "rift.job.spawn{ cmd = 'x', no_undo_group = true }")
            .contains("no_undo_group is not supported yet")
    );
    assert!(started_jobs(&host).is_empty());
}

#[test]
fn job_quota_is_per_plugin() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let host = make_host();
    load_as(
        &host,
        dir.path(),
        "greedy.lua",
        "for _ = 1, 16 do rift.job.spawn{ cmd = 'tool' } end
         local ok, err = pcall(rift.job.exec, 'tool')
         assert(not ok and tostring(err):find('job quota exceeded'), tostring(err))",
    );
    load_as(
        &host,
        dir.path(),
        "modest.lua",
        "assert(rift.job.spawn{ cmd = 'tool' }:is_valid())",
    );
    assert_eq!(started_jobs(&host).len(), 17);
    exec_ok(&host, "assert(#rift.job.list() == 17)");
}

fn job_run_host() -> (LuaHost, u64) {
    let host = make_host();
    exec_ok(
        &host,
        "_G.results = {}
         _G.j = rift.job.run({ 'tool', 'arg' }, { cwd = 'work' }, function(err, result)
           _G.results[#_G.results + 1] = { err = err, result = result }
         end)",
    );
    let started = started_jobs(&host);
    assert_eq!(
        started[0].1.command,
        JobCommand::Program {
            program: "tool".into(),
            args: vec!["arg".into()]
        }
    );
    assert_eq!(started[0].1.cwd.as_deref(), Some("work"));
    (host, started[0].0)
}

#[test]
fn job_run_collects_output_and_calls_back_once_on_exit() {
    let (host, id) = job_run_host();
    host.deliver_job_event(
        id,
        PluginJobEvent::Output(JobStream::Stdout, vec!["a".into(), "b".into()]),
    );
    host.deliver_job_event(
        id,
        PluginJobEvent::Output(JobStream::Stderr, vec!["warn".into()]),
    );
    exec_ok(&host, "assert(#_G.results == 0)");
    host.deliver_job_event(id, PluginJobEvent::Exit(2));
    exec_ok(
        &host,
        "assert(#_G.results == 1)
         local r = _G.results[1]
         assert(r.err == nil and r.result.code == 2)
         assert(r.result.stdout == 'a\\nb' and r.result.stderr == 'warn')",
    );
}

#[test]
fn job_run_reports_a_failed_start_as_an_error() {
    let (host, id) = job_run_host();
    host.deliver_job_event(id, PluginJobEvent::Failed("no such program".into()));
    exec_ok(
        &host,
        "assert(#_G.results == 1)
         assert(_G.results[1].err ~= nil and _G.results[1].result.code == -1)",
    );
}

#[test]
fn job_run_requires_a_callback() {
    let host = make_host();
    assert!(exec_err(&host, "rift.job.run('echo')").contains("callback is required"));
    assert!(started_jobs(&host).is_empty());
}
