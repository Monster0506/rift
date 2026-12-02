use super::common::*;
use super::*;
use crate::character::Character;
use crate::clipboard::Clip;
use crate::test_utils::MockTerminal;
use crate::wrap::RangeKind;

fn lua_editor(text: &str) -> Editor<MockTerminal> {
    let mut editor = create_editor();
    load_text(&mut editor, text);
    editor.plugin_host.mark_lua_used();
    editor.update_lua_state();
    editor
}

fn lua_ok(editor: &Editor<MockTerminal>, code: &str) {
    let err = editor.plugin_host.lua_exec(code);
    assert!(err.is_none(), "{err:?}");
}

fn clip(text: &str, kind: RangeKind) -> Clip {
    Clip::new(text.chars().map(Character::from).collect(), kind)
}

#[test]
fn ring_lists_yanks_newest_first_with_their_kinds() {
    let mut editor = lua_editor("one\n");
    editor.yank(clip("old\n", RangeKind::Linewise));
    editor.yank(clip("new", RangeKind::Charwise));
    editor.update_lua_state();

    lua_ok(
        &editor,
        "local ring = rift.clipboard.ring()
         assert(#ring == 2, #ring)
         assert(ring[1].text == 'new' and ring[1].kind == 'char')
         assert(ring[2].text == 'old\\n' and ring[2].kind == 'line')",
    );
}

#[test]
fn ring_reads_follow_later_yanks_after_a_resync() {
    let mut editor = lua_editor("one\n");
    lua_ok(&editor, "assert(#rift.clipboard.ring() == 0)");

    editor.yank(clip("fresh", RangeKind::Charwise));
    editor.update_lua_state();

    lua_ok(&editor, "assert(rift.clipboard.ring()[1].text == 'fresh')");
}

#[cfg(not(feature = "system_clipboard"))]
#[test]
fn system_set_raises_when_the_system_clipboard_is_not_compiled_in() {
    let editor = lua_editor("one\n");
    lua_ok(
        &editor,
        "local ok, err = pcall(rift.clipboard.system.set, 'x')
         assert(not ok and tostring(err):find('not available'), tostring(err))",
    );
}

#[test]
fn system_get_and_refresh_agree_and_refresh_callbacks_run_deferred() {
    let editor = lua_editor("one\n");
    lua_ok(
        &editor,
        "_G.seen = 'unset'
         local text = rift.clipboard.system.refresh(function(err, value)
           _G.seen = { err = err, value = value }
         end)
         assert(text == rift.clipboard.system.get())
         assert(_G.seen == 'unset')",
    );
}

#[test]
fn cursor_hold_delay_is_a_setting_that_reaches_the_option_api() {
    let mut editor = lua_editor("one\n");
    lua_ok(
        &editor,
        "assert(rift.opt.get('plugins.cursor_hold_delay') == 400)",
    );

    lua_ok(&editor, "rift.opt.set('plugins.cursor_hold_delay', 50)");
    editor.apply_plugin_mutations();

    assert_eq!(editor.state.settings.cursor_hold_delay_ms(), 50);
}

#[test]
fn paste_event_carries_the_text_and_can_cancel_the_paste() {
    let mut editor = lua_editor("");
    lua_ok(
        &editor,
        "_G.pasted = {}
         rift.event.on('Paste', function(ev)
           _G.pasted[#_G.pasted + 1] = ev.text
           if ev.text == 'blocked' then ev.cancel() end
         end)",
    );
    feed_keys(&mut editor, "i");

    editor.handle_paste("kept");
    editor.handle_paste("blocked");

    assert_eq!(editor.active_document().buffer().to_string(), "kept");
    lua_ok(
        &editor,
        "assert(#_G.pasted == 2 and _G.pasted[1] == 'kept' and _G.pasted[2] == 'blocked')",
    );
}
