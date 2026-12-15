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

