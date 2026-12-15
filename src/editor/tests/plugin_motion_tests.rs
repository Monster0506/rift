//! Changes made by plugins animate like the same change made by a key, and
//! plugins can shape that motion.
use super::common::*;
use super::*;
use crate::test_utils::MockTerminal;
use std::time::Duration;

/// An editor with the default (animated) motion settings.
fn moving_editor(text: &str) -> Editor<MockTerminal> {
    let mut editor = create_editor();
    load_text(&mut editor, text);
    editor.state.settings.motion = crate::motion::MotionSettings::default();
    editor.plugin_host.mark_lua_used();
    editor.update_and_render().unwrap();
    editor.update_lua_state();
    editor
}

fn run(editor: &mut Editor<MockTerminal>, code: &str) {
    let err = editor.plugin_host.lua_exec(code);
    assert!(err.is_none(), "{err:?}");
    editor.apply_plugin_mutations();
    editor.update_lua_state();
}

fn animating(editor: &mut Editor<MockTerminal>) -> bool {
    editor.update_and_render().unwrap();
    editor.scheduler.animation_at.is_some()
}

/// Paint the change (an animation starts at the first paint that shows it),
/// then wait out the 250 ms default.
fn settle(editor: &mut Editor<MockTerminal>) {
    editor.update_and_render().unwrap();
    std::thread::sleep(Duration::from_millis(270));
    assert!(!animating(editor), "the animation ends");
}

#[test]
fn plugin_window_changes_animate_like_key_driven_ones() {
    let mut editor = moving_editor("one\n");
    run(&mut editor, "_G.right = rift.win():split({dir = 'right'})");
    assert!(animating(&mut editor), "split opens with motion");
    assert!(editor.split_frame.is_some());
    settle(&mut editor);

    run(&mut editor, "_G.right:resize({width = 10})");
    assert!(animating(&mut editor), "resize slides the divider");
    settle(&mut editor);

    run(&mut editor, "_G.below = _G.right:split({dir = 'down'})");
    settle(&mut editor);
    run(&mut editor, "_G.below:close()");
    assert!(animating(&mut editor), "close shrinks the window away");
    settle(&mut editor);

    run(&mut editor, "rift.notify('hello', 'info')");
    assert!(animating(&mut editor), "notification slides in");
}

#[test]
fn closing_the_last_split_grows_the_kept_window_then_draws_it_alone() {
    let mut editor = moving_editor(&numbered_rows());
    run(&mut editor, "_G.right = rift.win():split({dir = 'right'})");
    settle(&mut editor);
    run(&mut editor, "_G.right:close()");

    let screen = render_ascii(&mut editor);
    let divider = screen.lines().next().unwrap_or_default().find('│');
    assert!(
        divider.is_some_and(|col| col > 40),
        "the divider slides right: {screen}"
    );
    assert!(editor.scheduler.animation_at.is_some());

    std::thread::sleep(Duration::from_millis(270));
    let screen = render_ascii(&mut editor);
    assert!(!screen.contains('│'), "one window, no divider: {screen}");
    assert_eq!(top_row(&mut editor), "row000");
    assert!(editor.scheduler.animation_at.is_none());
}

#[test]
fn resize_duration_replaces_the_setting_for_that_resize_only() {
    let mut editor = moving_editor("one\n");
    run(&mut editor, "_G.right = rift.win():split({dir = 'right'})");
    settle(&mut editor);

    run(&mut editor, "_G.right:resize({width = 10}, {duration = 0})");
    assert!(!animating(&mut editor), "duration 0 applies at once");
    assert!(editor.split_frame.is_none());

    run(
        &mut editor,
        "_G.right:resize({width = 30}, {duration = 40})",
    );
    assert!(animating(&mut editor));
    std::thread::sleep(Duration::from_millis(60));
    assert!(!animating(&mut editor), "a 40 ms resize is over at 60 ms");

    run(&mut editor, "_G.right:resize({width = 12})");
    assert!(animating(&mut editor));
    std::thread::sleep(Duration::from_millis(60));
    assert!(
        animating(&mut editor),
        "the next resize uses split_duration again"
    );
}

#[test]
fn resize_rejects_bad_motion_options() {
    let mut editor = moving_editor("one\n");
    run(&mut editor, "_G.right = rift.win():split({dir = 'right'})");
    run(
        &mut editor,
        "for _, motion in ipairs({ {duration = -1}, {duration = 1001}, {speed = 2} }) do \
           local ok, err = pcall(_G.right.resize, _G.right, {width = 10}, motion) \
           assert(not ok, 'accepted a bad motion option') \
           assert(tostring(err):find('duration') or tostring(err):find('unknown motion option'), tostring(err)) \
         end",
    );
}

#[test]
fn ease_out_matches_the_editor_curve() {
    let mut editor = moving_editor("one\n");
    run(
        &mut editor,
        "local e = rift.anim.ease_out \
         assert(e(0) == 0 and e(1) == 1 and e(-1) == 0 and e(2) == 1) \
         assert(e(0.5) > 0.5 and e(0.5) < 1) \
         assert(not pcall(e, 0/0))",
    );
}

fn screen<T: crate::term::TerminalBackend>(editor: &mut Editor<T>) -> Vec<String> {
    editor.update_and_render().unwrap();
    let cols = editor.render_system.compositor.cols();
    editor
        .render_system
        .compositor
        .get_composited_slice()
        .chunks(cols)
        .map(|row| row.iter().map(|cell| cell.to_char()).collect())
        .collect()
}

fn lua_ok<T: crate::term::TerminalBackend>(editor: &Editor<T>, code: &str) {
    let err = editor.plugin_host.lua_exec(code);
    assert!(err.is_none(), "{err:?}");
}

#[test]
fn several_plugin_floats_show_where_their_plugins_put_them() {
    let mut editor = moving_editor("text\n");
    run(
        &mut editor,
        "_G.a = rift.ui.float({ lines = { 'alpha' }, row = 3, col = 10, width = 9 }) \
         _G.b = rift.ui.float({ lines = { 'beta' }, row = 8, col = 30, width = 8 })",
    );
    let span = |row: &str, start: usize, end: usize| -> String {
        row.chars().skip(start).take(end - start).collect()
    };
    let rows = screen(&mut editor);
    assert_eq!(span(&rows[2], 10, 19), "╭───────╮");
    assert_eq!(span(&rows[3], 10, 19), "│alpha  │");
    assert_eq!(span(&rows[8], 30, 38), "│beta  │");

    run(&mut editor, "_G.a:update({ row = 12, col = 0 })");
    let rows = screen(&mut editor);
    assert!(!rows[3].contains("alpha"), "the old position is erased");
    assert_eq!(
        span(&rows[12], 0, 9),
        "│alpha  │",
        "moved without resending lines"
    );

    run(&mut editor, "_G.a:close() _G.b:close()");
    let rows = screen(&mut editor);
    assert!(rows
        .iter()
        .all(|row| !row.contains("alpha") && !row.contains("beta")));
}

#[test]
fn esc_closes_the_newest_focused_float_and_its_handle() {
    let mut editor = editor_with_text("one\ntwo\nthree\n");
    editor.plugin_host.mark_lua_used();
    editor.update_lua_state();
    lua_ok(
        &editor,
        "_G.dialog = rift.ui.float({ lines = { 'dialog' } }) \
         _G.hud = rift.ui.float({ lines = { 'hud' }, row = 1, col = 0, focus = false })",
    );
    editor.apply_plugin_mutations();

    press(&mut editor, &keys("<Esc>"));
    editor.update_lua_state();
    lua_ok(
        &editor,
        "assert(not _G.dialog:is_valid(), 'Esc closed the dialog') \
         assert(_G.hud:is_valid(), 'a float without focus stays')",
    );
    assert!(screen(&mut editor).iter().any(|row| row.contains("hud")));

    press(&mut editor, &keys("j"));
    assert_eq!(
        editor.active_document().buffer().get_line(),
        1,
        "keys reach the buffer while only unfocused floats are open"
    );
}

fn numbered_rows() -> String {
    (0..200).map(|i| format!("row{i:03}\n")).collect()
}

/// The text of the first screen row of the left-most window.
fn top_row(editor: &mut Editor<MockTerminal>) -> String {
    let screen = render_ascii(editor);
    let first = screen.lines().next().unwrap_or_default();
    first
        .split_whitespace()
        .find(|word| word.starts_with("row"))
        .unwrap_or_default()
        .to_owned()
}

#[test]
fn plugin_scroll_holds_until_the_cursor_moves() {
    let mut editor = moving_editor(&numbered_rows());
    editor.state.settings.motion = crate::motion::MotionSettings::STILL;
    run(&mut editor, "rift.win():set_scroll(101, 0)");
    assert_eq!(top_row(&mut editor), "row100");
    assert_eq!(top_row(&mut editor), "row100", "later frames keep it");

    editor
        .active_document()
        .set_cursor(5 * 7, crate::document::ops::CursorCause::User)
        .unwrap();
    assert_eq!(
        top_row(&mut editor),
        "row000",
        "moving the cursor follows it again"
    );
}

#[test]
fn plugin_scroll_reaches_an_unfocused_split() {
    let mut editor = moving_editor(&numbered_rows());
    editor.state.settings.motion = crate::motion::MotionSettings::STILL;
    do_vsplit(&mut editor);
    editor.update_lua_state();
    run(
        &mut editor,
        "local cur = rift.win() \
         for _, w in ipairs(rift.win.list()) do if w ~= cur then w:set_scroll(51, 0) end end",
    );
    let screen = render_ascii(&mut editor);
    let first = screen.lines().next().unwrap_or_default();
    assert!(
        first.contains("row050") && first.contains("row000"),
        "{first}"
    );
}

#[test]
fn plugin_scroll_animates_and_takes_a_duration() {
    let mut editor = moving_editor(&numbered_rows());
    run(&mut editor, "rift.win():set_scroll(101, 0)");
    let shown = top_row(&mut editor);
    assert!(
        shown.as_str() > "row000" && shown.as_str() < "row100",
        "{shown}"
    );
    assert!(editor.scheduler.animation_at.is_some());
    std::thread::sleep(Duration::from_millis(270));
    assert_eq!(top_row(&mut editor), "row100");
    assert!(!animating(&mut editor), "no stale-axis scroll afterwards");

    run(&mut editor, "rift.win():set_scroll(121, 0, {duration = 0})");
    assert_eq!(top_row(&mut editor), "row120", "duration 0 jumps");
    assert!(editor.scheduler.animation_at.is_none());

    run(
        &mut editor,
        "rift.win():set_scroll(122, 0, {duration = 40})",
    );
    top_row(&mut editor);
    assert!(
        editor.scheduler.animation_at.is_some(),
        "a requested duration animates even a one-row scroll"
    );
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(top_row(&mut editor), "row121");
    assert!(editor.scheduler.animation_at.is_none());
}
