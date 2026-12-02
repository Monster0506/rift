use super::common::*;
use crate::editor::Editor;

fn lua(editor: &mut Editor<KeyQueue>, source: &str) {
    editor.plugin_host.mark_lua_used();
    editor.update_lua_state();
    let error = editor.plugin_host.lua_exec(source);
    assert!(error.is_none(), "{error:?}");
    editor.apply_plugin_mutations();
}

#[test]
fn map_buffer_scope_shadows_global_only_in_that_buffer() {
    let mut editor = editor_with_text("abcd");
    let active = editor.active_document_id().get();
    lua(&mut editor, &rift_source(active));
    lua(&mut editor, "first:show()");
    press(&mut editor, &keys("<F9>"));
    assert_eq!(editor.active_document().buffer().cursor(), 3);
    lua(&mut editor, "other:show()");
    press(&mut editor, &keys("<F9>"));
    assert_eq!(editor.active_document().buffer().cursor(), 1);
    lua(
        &mut editor,
        "first:show(); rift.map.del('n', '<f9>', {buf = first.id})",
    );
    press(&mut editor, &keys("0<F9>"));
    assert_eq!(editor.active_document().buffer().cursor(), 1);
}

fn rift_source(active: u64) -> String {
    r"
    first = rift.buf(ACTIVE)
    other = rift.buf.create{scratch=true, lines={'abcd'}}
    rift.map.set('n', '<F9>', 'editor:move:right')
    rift.map.set('normal', '<F9>', function() return '$' end, {buf=first, expr=true})
    for _, row in ipairs(rift.map.list('n', {buf=first})) do
        if row.keys == '<F9>' then
            assert(row.buf == first and row.expr and row.rhs == 'function')
            return
        end
    end
    error('local mapping missing')"
        .replace("ACTIVE", &active.to_string())
}

#[test]
fn map_nowait_runs_a_short_binding_before_its_longer_prefix() {
    let mut editor = editor_with_text("abcd");
    lua(
        &mut editor,
        r"
        rift.map.set('n', '<F9>', 'editor:move:right')
        rift.map.set('n', '<F9>x', 'editor:move:line:end')",
    );
    press(&mut editor, &keys("<F9>"));
    assert_eq!(editor.active_document().buffer().cursor(), 0);
    press(&mut editor, &keys("x"));
    assert_eq!(editor.active_document().buffer().cursor(), 3);
    press(&mut editor, &keys("0"));
    lua(
        &mut editor,
        "rift.map.set('normal', '<f9>', 'editor:move:right', {nowait=true})",
    );
    press(&mut editor, &keys("<F9>"));
    assert_eq!(editor.active_document().buffer().cursor(), 1);
}

#[test]
fn deleting_a_remapped_function_restores_the_default_not_the_old_function() {
    let mut editor = editor_with_text("abcd");
    lua(
        &mut editor,
        r"
        rift.map.set('n', 'l', function() error('old mapping') end)
        rift.map.set('normal', 'l', function() return '$' end, {expr=true})",
    );
    press(&mut editor, &keys("l"));
    assert_eq!(editor.active_document().buffer().cursor(), 3);
    lua(&mut editor, "rift.map.del('n', 'l')");
    press(&mut editor, &keys("0l"));
    assert_eq!(editor.active_document().buffer().cursor(), 1);
}
