use super::common::*;
use super::*;
use crate::test_utils::MockTerminal;
use std::time::{Duration, Instant};

const DEADLINE: Duration = Duration::from_secs(10);
const CHILD_ENV: &str = "RIFT_PLUGIN_JOB_HANDLE_CHILD";

fn lua_editor() -> Editor<MockTerminal> {
    let editor = create_editor();
    editor.plugin_host.mark_lua_used();
    editor.update_lua_state();
    editor
}

fn run_lua(editor: &mut Editor<MockTerminal>, code: &str) {
    let err = editor.plugin_host.lua_exec(code);
    assert!(err.is_none(), "{err:?}");
    editor.apply_plugin_mutations();
}

fn lua_holds(editor: &Editor<MockTerminal>, condition: &str) -> bool {
    editor
        .plugin_host
        .lua_exec(&format!("assert({condition})"))
        .is_none()
}

fn tick_until(editor: &mut Editor<MockTerminal>, condition: &str) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        editor.tick().unwrap();
        if lua_holds(editor, condition) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {condition}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn echo_lines(lines: &[&str]) -> String {
    let commands: Vec<String> = lines.iter().map(|line| format!("echo {line}")).collect();
    commands.join(if cfg!(windows) { "&" } else { "; " })
}

fn long_running() -> &'static str {
    if cfg!(windows) {
        "ping -n 60 127.0.0.1"
    } else {
        "sleep 60; echo done"
    }
}

#[test]
fn stdin_echo_child() {
    use std::io::{BufRead, Write};
    if std::env::var_os(CHILD_ENV).is_none() {
        return;
    }
    let mut stdout = std::io::stdout();
    for line in std::io::stdin().lock().lines() {
        writeln!(stdout, "echo:{}", line.unwrap()).unwrap();
        stdout.flush().unwrap();
    }
}

#[test]
fn job_run_returns_the_output_of_a_real_process() {
    let mut editor = lua_editor();
    run_lua(
        &mut editor,
        &format!(
            "rift.job.run({:?}, function(err, result) _G.err = err _G.result = result end)",
            echo_lines(&["one", "two"])
        ),
    );
    tick_until(&mut editor, "_G.result ~= nil");
    assert!(lua_holds(
        &editor,
        "_G.err == nil and _G.result.code == 0 and _G.result.stdout == 'one\\ntwo' and _G.result.stderr == ''"
    ));
    assert!(lua_holds(&editor, "#rift.job.list() == 0"));
}

#[test]
fn job_handle_feeds_stdin_and_closes_it() {
    let mut editor = lua_editor();
    let exe = std::env::current_exe().unwrap();
    let test_name = format!(
        "{}::stdin_echo_child",
        module_path!().split_once("::").unwrap().1
    );
    run_lua(
        &mut editor,
        &format!(
            "_G.out = {{}}
             _G.job = rift.job.spawn{{ cmd = {exe:?}, args = {{ {test_name:?}, '--exact', '--nocapture', '-q' }},
               env = {{ {CHILD_ENV} = '1' }},
               on_stdout = function(lines) for _, l in ipairs(lines) do
                 if l:sub(1, 5) == 'echo:' then table.insert(_G.out, l) end end end,
               on_exit = function(code) _G.code = code end }}
             assert(_G.job:send('hello\\n'))"
        ),
    );
    tick_until(&mut editor, "#_G.out == 1");
    assert!(lua_holds(
        &editor,
        "_G.out[1] == 'echo:hello' and _G.job:is_valid() and _G.code == nil"
    ));

    run_lua(&mut editor, "assert(_G.job:close_stdin())");
    tick_until(&mut editor, "_G.code ~= nil");
    assert!(lua_holds(
        &editor,
        "_G.code == 0 and not _G.job:is_valid() and _G.job:info() == nil"
    ));
}

#[test]
fn job_handle_stop_ends_a_long_running_process() {
    let mut editor = lua_editor();
    run_lua(
        &mut editor,
        &format!(
            "_G.job = rift.job.exec({:?}, {{ on_exit = function(code) _G.code = code end }})
             assert(rift.job.list()[1] == _G.job and _G.job:info().shell == true)
             assert(_G.job:stop() == true)",
            long_running()
        ),
    );
    tick_until(&mut editor, "_G.code ~= nil");
    assert!(lua_holds(
        &editor,
        "not _G.job:is_valid() and _G.job:stop() == false"
    ));
}
