use super::services_tests::{exec_err, exec_ok, make_host};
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

#[test]
fn job_exec_queues_a_shell_command() {
    let host = make_host();
    exec_ok(
        &host,
        "_G.j = rift.job.shell('echo hi | cat')
         local info = _G.j:info()
         assert(info.shell == true and info.cmd == 'echo hi | cat' and info.args == nil)",
    );
    let started = started_jobs(&host);
    assert_eq!(
        started[0].1.command,
        JobCommand::Shell("echo hi | cat".into())
    );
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
