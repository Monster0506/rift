use super::common::*;
use super::*;
use crate::document::manager::Placement;
use crate::document::Document;
use crate::plugin::events::EventPayload;
use crate::term::TerminalSpec;
use crate::test_utils::MockTerminal;
use std::time::{Duration, Instant};

const DEADLINE: Duration = Duration::from_secs(30);

const DUMP: &str = "_G.dump = function(t)
    local out = {}
    for _, row in ipairs(t:lines(1, -1)) do out[#out + 1] = row.text end
    return table.concat(out, '\\n')
end";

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
    editor.update_lua_state();
}

fn lua_holds(editor: &Editor<MockTerminal>, condition: &str) -> bool {
    editor.update_lua_state();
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
            "timed out waiting for {condition}\n{:?}",
            editor
                .plugin_host
                .lua_exec("error(_G.dump and _G.dump(_G.t) or 'no dump')")
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

type Command = (String, Vec<String>);

fn say(word: &str) -> Command {
    if cfg!(windows) {
        ("cmd".into(), vec!["/C".into(), "echo".into(), word.into()])
    } else {
        ("sh".into(), vec!["-c".into(), format!("echo {word}")])
    }
}

fn exit_with(code: i32) -> Command {
    if cfg!(windows) {
        (
            "cmd".into(),
            vec!["/C".into(), "exit".into(), code.to_string()],
        )
    } else {
        ("sh".into(), vec!["-c".into(), format!("exit {code}")])
    }
}

fn print_file(path: &std::path::Path) -> Command {
    let path = path.to_string_lossy().into_owned();
    if cfg!(windows) {
        ("cmd".into(), vec!["/C".into(), "type".into(), path])
    } else {
        ("sh".into(), vec!["-c".into(), format!("cat {path}")])
    }
}

fn interactive_shell() -> Command {
    if cfg!(windows) {
        ("cmd".into(), Vec::new())
    } else {
        ("sh".into(), Vec::new())
    }
}

fn open_snippet((program, args): &Command) -> String {
    let args: Vec<String> = args.iter().map(|arg| format!("{arg:?}")).collect();
    format!("cmd = {program:?}, args = {{ {} }}", args.join(", "))
}

fn open_in_lua(editor: &mut Editor<MockTerminal>, command: &Command) {
    run_lua(editor, DUMP);
    run_lua(
        editor,
        &format!("_G.t = rift.term.open{{ {} }}", open_snippet(command)),
    );
}

#[test]
fn open_returns_a_handle_that_of_and_list_find_while_hidden() {
    let mut editor = lua_editor();
    run_lua(
        &mut editor,
        &format!(
            "local t = rift.term.open{{ {} }}
             assert(t:is_valid() and t:buf().id > 0)
             assert(rift.term.of(t:buf()) == t and rift.term.list()[1] == t)
             assert(rift.term.of(rift.buf()) == nil)
             _G.t = t",
            open_snippet(&say("hi"))
        ),
    );
    assert!(lua_holds(
        &editor,
        "#rift.term.list() == 1 and rift.term.of(_G.t:buf().id) == _G.t and _G.t:is_valid()"
    ));
    let terminal = editor
        .document_manager
        .documents_iter()
        .find(|doc| doc.is_terminal())
        .unwrap()
        .id;
    assert!(editor.split_tree.windows_for_document(terminal).is_empty());
    assert_ne!(editor.active_document_id(), terminal);
    assert!(lua_holds(
        &editor,
        &format!(
            "rift.term.of({}) == _G.t and rift.term.of(rift.buf()) == nil",
            terminal.get()
        )
    ));
    assert!(lua_holds(
        &editor,
        "(function() local i = _G.t:info() return i.rows > 0 and i.cols > 0 and i.buf == _G.t:buf() end)()"
    ));
}

#[test]
fn lines_read_a_terminal_nobody_is_showing() {
    let mut editor = lua_editor();
    // The final output and TermExit may arrive in the same batch. Keep
    // the shell alive until we have inspected the live buffer.
    open_in_lua(&mut editor, &interactive_shell());
    run_lua(&mut editor, "_G.t:send('echo marker-xyz\\r')");
    tick_until(&mut editor, "_G.dump(_G.t):find('marker-xyz', 1, true)");
    assert!(lua_holds(
        &editor,
        "(function()
            local i = _G.t:info()
            local rows = _G.t:lines(i.screen_top)
            return i.lines == i.history + i.rows
                and i.screen_top == i.history + 1
                and #rows == i.rows
                and i.cursor.row >= i.screen_top
                and i.history_limit == 10000
                and not i.alt_screen
        end)()"
    ));
    run_lua(&mut editor, "_G.t:send('exit\\r')");
    tick_until(&mut editor, "not _G.t:is_valid()");
}

#[test]
fn exit_raises_term_exit_with_the_code_then_closes_the_buffer() {
    let mut editor = lua_editor();
    run_lua(
        &mut editor,
        "_G.exits = {}
         rift.event.on('TermExit', function(ev)
             local info = rift.term.of(ev.buf.id):info()
             _G.exits[#_G.exits + 1] = {
                 same = ev.buf.id == _G.t:buf().id, code = ev.code,
                 exited = info.exited, info_code = info.exit_code,
             }
         end)",
    );
    open_in_lua(&mut editor, &exit_with(3));
    tick_until(&mut editor, "#_G.exits == 1 and not _G.t:is_valid()");
    assert!(lua_holds(
        &editor,
        "_G.exits[1].code == 3 and _G.exits[1].exited and _G.exits[1].info_code == 3
         and _G.exits[1].same"
    ));
    assert!(editor
        .document_manager
        .documents_iter()
        .all(|doc| !doc.is_terminal()));
}

#[test]
fn many_lines_past_a_small_history_keep_a_monotonic_total() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lines.txt");
    let text: String = (1..=400).map(|n| format!("line {n}\r\n")).collect();
    std::fs::write(&file, text).unwrap();
    let (program, args) = print_file(&file);

    let mut editor = lua_editor();
    let id = editor.document_manager.next_id();
    let (doc, rx) = Document::new_terminal(
        id,
        6,
        40,
        TerminalSpec {
            program: Some(program),
            args,
            history: Some(50),
            ..TerminalSpec::default()
        },
    )
    .unwrap();
    editor.open_buffer(doc, Placement::Background);
    editor.start_terminal_job(id, rx);
    run_lua(&mut editor, DUMP);
    run_lua(
        &mut editor,
        &format!(
            "_G.t = rift.term.of({})
             _G.samples = {{}}
             _G.sample = function()
                 local i = _G.t:info()
                 _G.samples[#_G.samples + 1] = {{ i.total_scrolled, i.history, i.epoch }}
             end",
            id.get()
        ),
    );
    run_lua(
        &mut editor,
        "rift.event.on('TermExit', function()
             _G.sample()
             _G.final = _G.t:info()
             _G.final_text = _G.dump(_G.t)
         end)",
    );
    let deadline = Instant::now() + DEADLINE;
    while !lua_holds(&editor, "_G.final ~= nil") {
        assert!(Instant::now() < deadline, "terminal never exited");
        run_lua(&mut editor, "if _G.t:is_valid() then _G.sample() end");
        editor.tick().unwrap();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(lua_holds(
        &editor,
        "(function()
            local previous = 0
            for _, s in ipairs(_G.samples) do
                if s[1] < previous or s[2] > 50 then return false end
                previous = s[1]
            end
            local i = _G.final
            return i.history == 50 and i.history_limit == 50 and i.total_scrolled > 75
                and i.total_scrolled >= previous and i.exited
        end)()"
    ));
    assert!(lua_holds(
        &editor,
        "_G.final_text:find('line 400', 1, true) ~= nil"
    ));
}

#[test]
fn send_writes_typed_input_to_the_terminal() {
    let mut editor = lua_editor();
    open_in_lua(&mut editor, &interactive_shell());
    run_lua(&mut editor, "_G.t:send('echo send-works\\r')");
    tick_until(
        &mut editor,
        "select(2, _G.dump(_G.t):gsub('send%-works', '')) >= 2",
    );
    run_lua(&mut editor, "_G.t:send('exit\\r')");
    tick_until(&mut editor, "not _G.t:is_valid()");
}

#[test]
fn term_open_and_output_are_raised_for_a_hidden_terminal() {
    let mut editor = lua_editor();
    run_lua(
        &mut editor,
        "_G.opened, _G.seen = {}, {}
         rift.event.on('TermOpen', function(ev) _G.opened[#_G.opened + 1] = ev.buf.id end)
         rift.event.on('TermOutput', function(ev)
             _G.seen[#_G.seen + 1] = {
                 buf = ev.buf.id, history = ev.history,
                 total = ev.total_scrolled, epoch = ev.epoch,
             }
         end)",
    );
    open_in_lua(&mut editor, &interactive_shell());
    run_lua(&mut editor, "_G.t:send('echo hello-events\\r')");
    tick_until(&mut editor, "#_G.opened == 1 and #_G.seen >= 1");
    assert!(lua_holds(
        &editor,
        "_G.opened[1] == _G.t:buf().id and _G.seen[1].buf == _G.t:buf().id
         and _G.seen[1].history >= 0 and _G.seen[1].total >= 0 and _G.seen[1].epoch >= 0"
    ));

    let buf = editor
        .document_manager
        .documents_iter()
        .find(|doc| doc.is_terminal())
        .unwrap()
        .id;
    editor.deliver_frame_events();
    run_lua(&mut editor, "_G.seen = {}");
    for total_scrolled in [10, 20] {
        editor.raise(EventPayload::TermOutput {
            buf,
            history: 2,
            total_scrolled,
            epoch: 7,
        });
    }
    assert!(lua_holds(&editor, "#_G.seen == 0"));
    editor.deliver_frame_events();
    assert!(lua_holds(
        &editor,
        "#_G.seen == 1 and _G.seen[1].total == 20 and _G.seen[1].epoch == 7"
    ));
    run_lua(&mut editor, "_G.t:send('exit\\r')");
    tick_until(&mut editor, "not _G.t:is_valid()");
}

#[test]
fn a_program_that_cannot_start_fails_the_reserved_handle() {
    let mut editor = lua_editor();
    run_lua(
        &mut editor,
        "_G.t = rift.term.open{ cmd = 'rift-no-such-program-for-terminals' }
         assert(_G.t:is_valid())",
    );
    assert!(lua_holds(&editor, "not _G.t:is_valid()"));
    assert!(lua_holds(
        &editor,
        "tostring(select(2, pcall(_G.t.buf, _G.t))):find('creation failed', 1, true)"
    ));
    assert!(editor
        .document_manager
        .documents_iter()
        .all(|doc| !doc.is_terminal()));
}
