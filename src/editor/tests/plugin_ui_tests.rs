use super::common::*;
use super::*;
use crate::mode::Mode;

fn lua_ok(editor: &mut Editor<KeyQueue>, code: &str) {
    let err = editor.plugin_host.lua_exec(code);
    assert!(err.is_none(), "{err:?}");
    editor.apply_plugin_mutations();
}

fn lua_err(editor: &mut Editor<KeyQueue>, code: &str) -> String {
    let err = editor.plugin_host.lua_exec(code).expect(code);
    editor.apply_plugin_mutations();
    err
}

fn holds(editor: &mut Editor<KeyQueue>, condition: &str) {
    lua_ok(editor, &format!("assert({condition})"));
}

fn screen(editor: &mut Editor<KeyQueue>) -> String {
    editor.update_and_render().unwrap();
    compositor_ascii(editor)
}

fn status_row(editor: &mut Editor<KeyQueue>) -> String {
    screen(editor).lines().last().unwrap().to_string()
}

fn load_plugin(editor: &mut Editor<KeyQueue>, dir: &std::path::Path, name: &str, source: &str) {
    let path = dir.join(format!("{name}.lua"));
    std::fs::write(&path, source).expect("write failed");
    let err = editor.plugin_host.lua_load_file(&path);
    assert!(err.is_none(), "{err:?}");
    editor.apply_plugin_mutations();
}

const RECORD: &str = "_G.calls = 0
    function _G.record(...) _G.calls = _G.calls + 1; _G.args = table.pack(...) end";

#[test]
fn status_items_fill_from_each_edge_by_priority() {
    let mut editor = editor_with_text("hello\n");
    lua_ok(
        &mut editor,
        "rift.ui.status{ id = 'low', priority = 1, render = function() return 'LOW' end }
         rift.ui.status{ id = 'high', priority = 9, render = function() return 'HIGH' end }
         rift.ui.status{ id = 'near', place = 'right', priority = 9, render = function() return 'NEAR' end }
         rift.ui.status{ id = 'far', place = 'right', priority = 1, render = function() return 'FAR' end }",
    );

    let row = status_row(&mut editor);

    assert!(
        row.find("HIGH").unwrap() < row.find("LOW").unwrap(),
        "{row}"
    );
    assert!(
        row.find("FAR").unwrap() < row.find("NEAR").unwrap(),
        "{row}"
    );
    assert!(row.trim_end().ends_with("NEAR"), "{row}");
    assert!(
        row.find("[No Name]").unwrap() < row.find("FAR").unwrap(),
        "{row}"
    );
}

#[test]
fn status_render_runs_only_when_dirty() {
    let mut editor = editor_with_text("hello\n");
    lua_ok(
        &mut editor,
        "_G.n = 0
         _G.item = rift.ui.status{ id = 'count', render = function()
             _G.n = _G.n + 1
             return 'count' .. _G.n
         end }",
    );
    assert!(status_row(&mut editor).contains("count1"));
    assert!(status_row(&mut editor).contains("count1"));
    holds(&mut editor, "_G.n == 1");

    lua_ok(&mut editor, "_G.item:refresh()");
    assert!(status_row(&mut editor).contains("count2"));

    press(&mut editor, &keys("l"));
    assert!(status_row(&mut editor).contains("count3"));
    holds(&mut editor, "_G.n == 3");
}

#[test]
fn status_context_reports_mode_and_cursor() {
    let mut editor = editor_with_text("hello\nworld\n");
    lua_ok(
        &mut editor,
        "rift.ui.status{ id = 'ctx', render = function(ctx)
             return ctx.mode .. ':' .. ctx.cursor.row .. ',' .. ctx.cursor.col
         end }",
    );
    assert!(status_row(&mut editor).contains("normal:1,0"));

    press(&mut editor, &keys("jl"));
    assert!(status_row(&mut editor).contains("normal:2,1"));

    press(&mut editor, &keys("i"));
    assert!(status_row(&mut editor).contains("insert:2,1"));
}

#[test]
fn status_item_remove_replace_and_failures() {
    let mut editor = editor_with_text("hello\n");
    lua_ok(
        &mut editor,
        "_G.first = rift.ui.status{ id = 'x', render = function() return 'ONE' end }",
    );
    assert!(status_row(&mut editor).contains("ONE"));

    lua_ok(
        &mut editor,
        "_G.second = rift.ui.status{ id = 'x', render = function() return 'TWO' end }
         assert(not _G.first:is_valid() and _G.second:is_valid())",
    );
    let row = status_row(&mut editor);
    assert!(row.contains("TWO") && !row.contains("ONE"), "{row}");

    lua_ok(
        &mut editor,
        "assert(_G.second:remove() == true and _G.second:remove() == false)",
    );
    assert!(!status_row(&mut editor).contains("TWO"));

    lua_ok(
        &mut editor,
        "_G.bad = rift.ui.status{ id = 'bad', render = function() error('boom') end }",
    );
    let row = status_row(&mut editor);
    assert!(!row.contains("boom"), "{row}");
    holds(&mut editor, "not _G.bad:is_valid()");
}

#[test]
fn status_rejects_winbar_unknown_options_and_quota_overflow() {
    let mut editor = editor_with_text("hello\n");
    let err = lua_err(
        &mut editor,
        "rift.ui.status{ id = 'w', place = 'winbar', render = function() return 'w' end }",
    );
    assert!(err.contains("unknown place \"winbar\""), "{err}");

    let err = lua_err(
        &mut editor,
        "rift.ui.status{ id = 'w', render = function() return 'w' end, colour = 'red' }",
    );
    assert!(err.contains("unknown option \"colour\""), "{err}");

    let err = lua_err(&mut editor, "rift.ui.status{ id = 'w' }");
    assert!(err.contains("render must be a function"), "{err}");

    let err = lua_err(
        &mut editor,
        "for i = 1, 9 do
             rift.ui.status{ id = 'item' .. i, render = function() return 'x' end }
         end",
    );
    assert!(err.contains("quota"), "{err}");
}

#[test]
fn status_items_vanish_when_their_plugin_unloads() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let mut editor = editor_with_text("hello\n");
    load_plugin(
        &mut editor,
        dir.path(),
        "badge",
        "rift.ui.status{ id = 'badge', place = 'right', render = function() return 'BADGE' end }",
    );
    assert!(status_row(&mut editor).contains("BADGE"));

    lua_ok(&mut editor, "rift.plugin.unload('badge')");

    assert!(!status_row(&mut editor).contains("BADGE"));
}

#[test]
fn input_collects_typed_text_and_delivers_once() {
    let mut editor = editor_with_text("hello\n");
    lua_ok(
        &mut editor,
        &format!(
            "{RECORD}
             rift.ui.input({{ prompt = 'Name', default = 'ab' }}, record)"
        ),
    );
    assert_eq!(editor.current_mode, Mode::Rename);
    assert!(editor.popup.is_open());
    assert!(screen(&mut editor).contains("Name"));

    press(&mut editor, &keys("jk<BS>c<CR>"));

    holds(&mut editor, "_G.calls == 1 and _G.args[1] == 'abjc'");
    assert_eq!(editor.current_mode, Mode::Normal);
    assert!(!editor.popup.is_open());

    press(&mut editor, &keys("<Esc>"));
    holds(&mut editor, "_G.calls == 1");
}

#[test]
fn input_cancel_delivers_nil() {
    let mut editor = editor_with_text("hello\n");
    lua_ok(
        &mut editor,
        &format!("{RECORD} rift.ui.input({{ prompt = 'Name' }}, record)"),
    );

    press(&mut editor, &keys("abc<Esc>"));

    holds(
        &mut editor,
        "_G.calls == 1 and _G.args.n == 1 and _G.args[1] == nil",
    );
    assert_eq!(editor.current_mode, Mode::Normal);
    assert!(!editor.popup.is_open());
    assert_eq!(editor.state.command_line, "");
}

#[test]
fn input_tab_cycles_completions() {
    let mut editor = editor_with_text("hello\n");
    lua_ok(
        &mut editor,
        &format!(
            "{RECORD}
             rift.ui.input({{ complete = {{ 'alpha', 'alps', 'beta' }} }}, record)"
        ),
    );

    press(&mut editor, &keys("al<Tab>"));
    assert_eq!(editor.state.command_line, "alpha");
    press(&mut editor, &keys("<Tab>"));
    assert_eq!(editor.state.command_line, "alps");
    press(&mut editor, &keys("<S-Tab>"));
    assert_eq!(editor.state.command_line, "alpha");
    press(&mut editor, &keys("<CR>"));

    holds(&mut editor, "_G.calls == 1 and _G.args[1] == 'alpha'");
}

#[test]
fn input_completion_function_sees_current_text() {
    let mut editor = editor_with_text("hello\n");
    lua_ok(
        &mut editor,
        &format!(
            "{RECORD}
             rift.ui.input({{ complete = function(text) return {{ text .. '1', text .. '2' }} end }}, record)"
        ),
    );

    press(&mut editor, &keys("ab<Tab><Tab><CR>"));

    holds(&mut editor, "_G.args[1] == 'ab2'");
}

#[test]
fn select_returns_the_chosen_item_and_index() {
    let mut editor = editor_with_text("hello\n");
    lua_ok(
        &mut editor,
        &format!(
            "{RECORD}
             rift.ui.select({{ 'a', 'b', 'c' }}, {{ prompt = 'Pick' }}, record)"
        ),
    );
    assert!(editor.popup.is_open());
    let shown = screen(&mut editor);
    assert!(shown.contains("Pick") && shown.contains("> a"), "{shown}");

    press(&mut editor, &keys("jj"));
    assert!(screen(&mut editor).contains("> c"));
    press(&mut editor, &keys("k<CR>"));

    holds(
        &mut editor,
        "_G.calls == 1 and _G.args[1] == 'b' and _G.args[2] == 2",
    );
    assert!(!editor.popup.is_open());
    assert_eq!(editor.current_mode, Mode::Normal);
}

#[test]
fn select_is_modal_and_cancel_delivers_nil() {
    let mut editor = editor_with_text("hello\n");
    lua_ok(
        &mut editor,
        &format!("{RECORD} rift.ui.select({{ 'a', 'b' }}, nil, record)"),
    );

    press(&mut editor, &keys("xx"));
    assert_eq!(editor.active_document().buffer().to_string(), "hello\n");
    press(&mut editor, &keys("<Esc>"));

    holds(
        &mut editor,
        "_G.calls == 1 and _G.args[1] == nil and _G.args[2] == nil",
    );
    press(&mut editor, &keys("x"));
    assert_eq!(editor.active_document().buffer().to_string(), "ello\n");
}

#[test]
fn select_formats_table_items_and_picks_by_digit() {
    let mut editor = editor_with_text("hello\n");
    lua_ok(
        &mut editor,
        &format!(
            "{RECORD}
             rift.ui.select({{ {{ name = 'x' }}, {{ name = 'y' }} }}, {{
                 format = function(item) return 'item ' .. item.name end,
             }}, record)"
        ),
    );
    assert!(screen(&mut editor).contains("item y"));

    press(&mut editor, &keys("2"));

    holds(&mut editor, "_G.args[1].name == 'y' and _G.args[2] == 2");
}

#[test]
fn select_rejects_table_items_without_format() {
    let mut editor = editor_with_text("hello\n");
    let err = lua_err(
        &mut editor,
        "rift.ui.select({ { name = 'x' } }, nil, function() end)",
    );
    assert!(err.contains("opts.format"), "{err}");
    assert!(!editor.popup.is_open());

    let err = lua_err(
        &mut editor,
        "rift.ui.select({ 'a' }, { preview = true }, function() end)",
    );
    assert!(err.contains("unknown option \"preview\""), "{err}");
}

#[test]
fn select_with_no_items_cancels_without_opening_anything() {
    let mut editor = editor_with_text("hello\n");
    lua_ok(
        &mut editor,
        &format!("{RECORD} rift.ui.select({{}}, nil, record)"),
    );

    holds(&mut editor, "_G.calls == 1 and _G.args[1] == nil");
    assert!(!editor.popup.is_open());
}

#[test]
fn select_scrolls_long_lists() {
    let mut editor = editor_with_text("hello\n");
    lua_ok(
        &mut editor,
        &format!(
            "{RECORD}
             local items = {{}}
             for i = 1, 40 do items[i] = 'entry' .. i end
             rift.ui.select(items, nil, record)"
        ),
    );
    press(&mut editor, &keys("G"));
    let shown = screen(&mut editor);
    assert!(
        shown.contains("> entry40") && !shown.contains("entry1 "),
        "{shown}"
    );

    press(&mut editor, &keys("<CR>"));
    holds(&mut editor, "_G.args[1] == 'entry40' and _G.args[2] == 40");
}

#[test]
fn confirm_defaults_to_yes_and_no_hotkeys() {
    let mut editor = editor_with_text("hello\n");
    lua_ok(
        &mut editor,
        &format!("{RECORD} rift.ui.confirm('Really?', record)"),
    );
    let shown = screen(&mut editor);
    assert!(
        shown.contains("Really?") && shown.contains("[Yes]"),
        "{shown}"
    );

    press(&mut editor, &keys("n"));
    holds(&mut editor, "_G.calls == 1 and _G.args[1] == 2");

    lua_ok(&mut editor, "rift.ui.confirm('Again?', record)");
    press(&mut editor, &keys("<CR>"));
    holds(&mut editor, "_G.calls == 2 and _G.args[1] == 1");
}

#[test]
fn confirm_custom_choices_use_ampersand_hotkeys_and_cancel_is_nil() {
    let mut editor = editor_with_text("hello\n");
    lua_ok(
        &mut editor,
        &format!(
            "{RECORD}
             rift.ui.confirm('Save?', {{ '&Save', 'Dis&card', 'Cancel' }}, record)"
        ),
    );

    press(&mut editor, &keys("c"));
    holds(&mut editor, "_G.args[1] == 2");

    lua_ok(
        &mut editor,
        "rift.ui.confirm('Save?', { '&Save', 'Dis&card', 'Cancel' }, record)",
    );
    press(&mut editor, &keys("<Tab><Tab><CR>"));
    holds(&mut editor, "_G.calls == 2 and _G.args[1] == 3");

    lua_ok(
        &mut editor,
        "rift.ui.confirm('Save?', { '&Save', 'Dis&card' }, record)",
    );
    press(&mut editor, &keys("<Esc>"));
    holds(&mut editor, "_G.calls == 3 and _G.args[1] == nil");
    assert!(!editor.popup.is_open());
}

#[test]
fn queued_prompts_open_one_after_another() {
    let mut editor = editor_with_text("hello\n");
    lua_ok(
        &mut editor,
        "_G.order = {}
         rift.ui.select({ 'a', 'b' }, nil, function(item) table.insert(order, 'select:' .. item) end)
         rift.ui.confirm('ok?', function(choice) table.insert(order, 'confirm:' .. choice) end)",
    );

    press(&mut editor, &keys("<CR>"));
    holds(&mut editor, "table.concat(order, ',') == 'select:a'");
    assert!(screen(&mut editor).contains("ok?"));

    press(&mut editor, &keys("y"));
    holds(
        &mut editor,
        "table.concat(order, ',') == 'select:a,confirm:1'",
    );
}

#[test]
fn pending_ui_requests_are_capped_per_plugin() {
    let mut editor = editor_with_text("hello\n");
    let err = lua_err(
        &mut editor,
        "for i = 1, 9 do rift.ui.confirm('q' .. i, function() end) end",
    );
    assert!(err.contains("quota"), "{err}");
}

#[test]
fn unloading_a_plugin_closes_its_prompts_without_delivery() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let mut editor = editor_with_text("hello\n");
    load_plugin(
        &mut editor,
        dir.path(),
        "asker",
        "_G.asked = 0
         rift.ui.select({ 'a', 'b' }, nil, function() _G.asked = _G.asked + 1 end)
         rift.ui.input({}, function() _G.asked = _G.asked + 1 end)
         rift.input.getchar(function() _G.asked = _G.asked + 1 end)",
    );
    assert!(editor.popup.is_open());

    lua_ok(&mut editor, "rift.plugin.unload('asker')");
    assert!(!editor.popup.is_open());
    assert_eq!(editor.current_mode, Mode::Normal);

    press(&mut editor, &keys("x"));
    holds(&mut editor, "_G.asked == 0");
    assert_eq!(editor.active_document().buffer().to_string(), "ello\n");
}

#[test]
fn unloading_an_input_prompt_leaves_the_command_line() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let mut editor = editor_with_text("hello\n");
    load_plugin(
        &mut editor,
        dir.path(),
        "namer",
        "_G.asked = 0
         rift.ui.input({ default = 'seed' }, function() _G.asked = _G.asked + 1 end)",
    );
    assert_eq!(editor.current_mode, Mode::Rename);

    lua_ok(&mut editor, "rift.plugin.unload('namer')");

    assert_eq!(editor.current_mode, Mode::Normal);
    assert_eq!(editor.state.command_line, "");
    assert!(!editor.popup.is_open());
    holds(&mut editor, "_G.asked == 0");
}

#[test]
fn getchar_takes_the_next_key_instead_of_normal_dispatch() {
    let mut editor = editor_with_text("hello\n");
    lua_ok(&mut editor, &format!("{RECORD} rift.input.getchar(record)"));

    press(&mut editor, &keys("x"));

    assert_eq!(editor.active_document().buffer().to_string(), "hello\n");
    holds(
        &mut editor,
        "_G.calls == 1 and _G.args[1] == nil and _G.args[2] == 'x'",
    );

    press(&mut editor, &keys("x"));
    assert_eq!(editor.active_document().buffer().to_string(), "ello\n");
    holds(&mut editor, "_G.calls == 1");
}

#[test]
fn getchar_reports_special_keys_in_notation_and_serves_waiters_in_order() {
    let mut editor = editor_with_text("hello\n");
    lua_ok(
        &mut editor,
        "_G.keys = {}
         rift.input.getchar(function(_, key) table.insert(keys, key) end)
         rift.input.getchar(function(_, key) table.insert(keys, key) end)
         rift.input.getchar(function(_, key) table.insert(keys, key) end)",
    );

    press(&mut editor, &keys("<C-x><Esc><Space>"));

    holds(
        &mut editor,
        "table.concat(keys, ',') == '<C-x>,<Esc>,<Space>'",
    );
    assert_eq!(editor.active_document().buffer().to_string(), "hello\n");
}

#[test]
fn a_cancelled_getchar_hands_the_next_key_back_to_the_editor() {
    let mut editor = editor_with_text("hello\n");
    lua_ok(
        &mut editor,
        "_G.calls = 0
         _G.capture = rift.input.getchar(function() _G.calls = _G.calls + 1 end)",
    );
    holds(&mut editor, "_G.capture:is_valid()");

    lua_ok(
        &mut editor,
        "_G.first = _G.capture:cancel() _G.second = _G.capture:cancel()",
    );
    holds(
        &mut editor,
        "_G.first == true and _G.second == false and not _G.capture:is_valid()",
    );

    press(&mut editor, &keys("x"));

    assert_eq!(editor.active_document().buffer().to_string(), "ello\n");
    holds(&mut editor, "_G.calls == 0");
}

#[test]
fn cancelling_one_capture_keeps_the_others_in_order() {
    let mut editor = editor_with_text("hello\n");
    lua_ok(
        &mut editor,
        "_G.seen = {}
         local function as(name) return function(_, key) table.insert(seen, name .. ':' .. key) end end
         rift.input.getchar(as('a'))
         local b = rift.input.getchar(as('b'))
         rift.input.getchar(as('c'))
         b:cancel()",
    );

    press(&mut editor, &keys("xyx"));

    holds(&mut editor, "table.concat(seen, ',') == 'a:x,c:y'");
    assert_eq!(editor.active_document().buffer().to_string(), "ello\n");
}

#[test]
fn cancelling_after_the_key_arrived_reports_false() {
    let mut editor = editor_with_text("hello\n");
    lua_ok(
        &mut editor,
        "_G.capture = rift.input.getchar(function() end)",
    );

    press(&mut editor, &keys("x"));

    holds(
        &mut editor,
        "not _G.capture:is_valid() and _G.capture:cancel() == false",
    );
    assert_eq!(editor.active_document().buffer().to_string(), "hello\n");
}

#[test]
fn getchar_can_be_rearmed_from_its_callback() {
    let mut editor = editor_with_text("hello\n");
    lua_ok(
        &mut editor,
        "_G.seen = {}
         local function again(_, key)
             table.insert(seen, key)
             if #seen < 2 then rift.input.getchar(again) end
         end
         rift.input.getchar(again)",
    );

    press(&mut editor, &keys("abx"));

    holds(&mut editor, "table.concat(seen, ',') == 'a,b'");
    assert_eq!(editor.active_document().buffer().to_string(), "ello\n");
}

#[test]
fn getchar_from_an_unloaded_plugin_is_dropped_and_the_key_dispatches() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let mut editor = editor_with_text("hello\n");
    load_plugin(
        &mut editor,
        dir.path(),
        "grabber",
        "_G.grabbed = 0 rift.input.getchar(function() _G.grabbed = _G.grabbed + 1 end)",
    );
    lua_ok(&mut editor, "rift.plugin.unload('grabber')");

    press(&mut editor, &keys("x"));

    holds(&mut editor, "_G.grabbed == 0");
    assert_eq!(editor.active_document().buffer().to_string(), "ello\n");
}

#[test]
fn getchar_waits_for_an_open_prompt_to_finish() {
    let mut editor = editor_with_text("hello\n");
    lua_ok(
        &mut editor,
        &format!(
            "{RECORD}
             rift.input.getchar(record)
             rift.ui.confirm('ok?', function() _G.answered = true end)"
        ),
    );

    press(&mut editor, &keys("y"));
    holds(&mut editor, "_G.answered == true and _G.calls == 0");

    press(&mut editor, &keys("z"));
    holds(&mut editor, "_G.calls == 1 and _G.args[2] == 'z'");
}

#[test]
fn messages_return_the_log_filtered_by_level_and_limit() {
    let mut editor = editor_with_text("hello\n");
    lua_ok(
        &mut editor,
        "rift.notify('first problem', 'error')
         rift.notify('chatter', 'info')
         rift.notify('second problem', 'error')
         _G.errors = nil
         rift.ui.messages({ level = 'error' }, function(err, list) _G.err = err; _G.errors = list end)
         rift.ui.messages({ level = 'error', limit = 1 }, function(_, list) _G.latest = list end)",
    );

    holds(&mut editor, "_G.err == nil and #_G.errors >= 2");
    holds(
        &mut editor,
        "_G.errors[#_G.errors].message == 'second problem'
         and _G.errors[#_G.errors - 1].message == 'first problem'
         and _G.errors[#_G.errors].kind == 'notification'
         and _G.errors[#_G.errors].level == 'error'
         and math.type(_G.errors[#_G.errors].time) == 'integer'",
    );
    holds(
        &mut editor,
        "#_G.latest == 1 and _G.latest[1].message == 'second problem'",
    );
}

#[test]
fn messages_reject_bad_options() {
    let mut editor = editor_with_text("hello\n");
    let err = lua_err(
        &mut editor,
        "rift.ui.messages({ level = 'loud' }, function() end)",
    );
    assert!(err.contains("unknown level"), "{err}");
    let err = lua_err(
        &mut editor,
        "rift.ui.messages({ limit = -1 }, function() end)",
    );
    assert!(err.contains("limit"), "{err}");
    let err = lua_err(
        &mut editor,
        "rift.ui.messages({ colour = 1 }, function() end)",
    );
    assert!(err.contains("unknown option"), "{err}");
}
