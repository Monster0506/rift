use super::*;
use crate::time::Instant;
use std::time::Duration;

const MS: Duration = Duration::from_millis(1);

pub(super) fn make_host() -> LuaHost {
    let host = LuaHost::new().expect("LuaHost::new failed");
    host.update_state(StateUpdate {
        mode: "normal",
        ..Default::default()
    });
    host
}

pub(super) fn exec_ok(host: &LuaHost, code: &str) {
    let error = host.exec(code);
    assert!(error.is_none(), "{error:?}");
}

pub(super) fn exec_err(host: &LuaHost, code: &str) -> String {
    host.exec(code).expect("expected a Lua error")
}

fn notified(host: &LuaHost) -> Vec<String> {
    host.drain_mutations()
        .into_iter()
        .filter_map(|m| match m {
            PluginMutation::Notify { message, .. } => Some(message),
            _ => None,
        })
        .collect()
}

pub(super) fn load_as(host: &LuaHost, dir: &std::path::Path, file: &str, src: &str) {
    let path = dir.join(file);
    std::fs::write(&path, src).expect("write failed");
    let error = host.load_file(&path);
    assert!(error.is_none(), "{error:?}");
}

#[test]
fn timer_handle_stops_and_reports_validity() {
    let host = make_host();
    exec_ok(
        &host,
        "_G.t = rift.timer.start(100, function() rift.notify('info', 'tick') end)
         assert(_G.t:is_valid())
         assert(tostring(_G.t) == 'timer:' .. _G.t.id)
         assert(rift.timer.list()[1] == _G.t)
         assert(_G.t:stop() == true)
         assert(not _G.t:is_valid() and _G.t:stop() == false)
         assert(#rift.timer.list() == 0)",
    );
    assert_eq!(host.next_timer_deadline(), None);
    assert!(!host.fire_due_timers(Instant::now() + 60_000 * MS));
    assert!(notified(&host).is_empty());
}

#[test]
fn timer_handle_is_interned_and_invalid_after_firing() {
    let host = make_host();
    exec_ok(
        &host,
        "_G.t = rift.timer.start(0, function() rift.notify('info', 'once') end)
         assert(rift.timer.list()[1] == _G.t)",
    );
    assert!(host.fire_due_timers(Instant::now() + MS));
    assert_eq!(notified(&host), ["once"]);
    exec_ok(&host, "assert(not _G.t:is_valid())");
}

#[test]
fn repeating_timer_handle_stays_valid_until_stopped() {
    let host = make_host();
    exec_ok(
        &host,
        "_G.t = rift.timer.start(50, function() rift.notify('info', 'tick') end, { ['repeat'] = true })",
    );
    let first = host.next_timer_deadline().expect("scheduled");
    assert!(host.fire_due_timers(first));
    assert_eq!(notified(&host), ["tick"]);
    exec_ok(&host, "assert(_G.t:is_valid()) _G.t:stop()");
    assert_eq!(host.next_timer_deadline(), None);
}

#[test]
fn flat_timer_is_still_callable_and_returns_an_id() {
    let host = make_host();
    exec_ok(
        &host,
        "local id = rift.timer(100, function() end)
         assert(math.type(id) == 'integer')
         assert(rift.timer_stop(id) == true)",
    );
}

#[test]
fn timer_start_rejects_undo_group_opt_out_and_bad_arguments() {
    let host = make_host();
    let error = exec_err(
        &host,
        "rift.timer.start(1, function() end, { no_undo_group = true })",
    );
    assert!(
        error.contains("no_undo_group is not supported yet"),
        "{error}"
    );
    assert_eq!(host.next_timer_deadline(), None);
    assert!(exec_err(&host, "rift.timer.start(1, 'nope')").contains("function"));
}

#[test]
fn timer_quota_is_per_plugin() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let host = make_host();
    load_as(
        &host,
        dir.path(),
        "greedy.lua",
        "for _ = 1, 64 do rift.timer.start(1000, function() end) end
         local ok, err = pcall(rift.timer.start, 1000, function() end)
         assert(not ok and tostring(err):find('timer quota exceeded'), tostring(err))
         assert(#rift.timer.list() == 64)",
    );
    load_as(
        &host,
        dir.path(),
        "modest.lua",
        "assert(rift.timer.start(1000, function() end):is_valid())",
    );
    exec_ok(
        &host,
        "local list = rift.timer.list()
         assert(#list == 65)
         for _, t in ipairs(list) do t:stop() end
         assert(rift.timer.start(1000, function() end):is_valid())",
    );
}

#[test]
fn schedule_runs_after_the_current_callback_in_call_order() {
    let host = make_host();
    exec_ok(
        &host,
        "rift.schedule(function()
           rift.notify('info', 'a')
           rift.schedule(function() rift.notify('info', 'c') end)
         end)
         rift.schedule(function() rift.notify('info', 'b') end)
         rift.notify('info', 'now')",
    );
    assert_eq!(notified(&host), ["now"]);
    assert!(host.fire_due_timers(Instant::now() + MS));
    assert_eq!(notified(&host), ["a", "b"]);
    assert!(host.fire_due_timers(Instant::now() + MS));
    assert_eq!(notified(&host), ["c"]);
    assert_eq!(host.next_timer_deadline(), None);
}

#[test]
fn schedule_rejects_a_non_function() {
    let host = make_host();
    assert!(exec_err(&host, "rift.schedule('nope')").contains("function"));
}

#[test]
fn throttle_runs_first_call_at_once_and_coalesces_the_rest_to_the_last() {
    let host = make_host();
    exec_ok(
        &host,
        "_G.f = rift.throttle(function(x) rift.notify('info', 'got ' .. x) end, 100)
         _G.f('a') _G.f('b') _G.f('c')",
    );
    assert_eq!(notified(&host), ["got a"]);
    let window = host.next_timer_deadline().expect("window is open");
    assert!(host.fire_due_timers(window));
    assert_eq!(notified(&host), ["got c"]);
    let next = host
        .next_timer_deadline()
        .expect("trailing call reopens the window");
    assert!(host.fire_due_timers(next));
    assert!(notified(&host).is_empty());
    assert_eq!(host.next_timer_deadline(), None);
    exec_ok(&host, "_G.f('d')");
    assert_eq!(notified(&host), ["got d"]);
}
