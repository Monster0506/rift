use super::{
    actions_api, build_presentation, diagnostic_api, parse_action, LuaHost, LuaSharedState,
};
use crate::plugin::PluginMutation;
use mlua::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

impl LuaHost {
    pub(super) fn register_annotations(
        lua: &Lua,
        api: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        Self::register_annotation_namespace(lua, api, shared)?;
        diagnostic_api::register(lua, api, shared)
    }
    fn register_annotation_namespace(
        lua: &Lua,
        api: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        let annotation = lua.create_table()?;
        let sh = Rc::clone(shared);
        annotation.set(
            "register_kind",
            lua.create_function(move |lua, (kind, opts): (String, LuaTable)| {
                register_kind(lua, &sh, kind, &opts)
            })?,
        )?;
        let sh = Rc::clone(shared);
        annotation.set(
            "on_action",
            lua.create_function(
                move |lua, (kind, verb, target): (String, String, LuaValue)| {
                    on_action(lua, &sh, kind, verb, target)
                },
            )?,
        )?;
        for (method, table_name) in CURSOR_HOOKS {
            let sh = Rc::clone(shared);
            annotation.set(
                method,
                lua.create_function(move |lua, (kind, handler): (String, LuaFunction)| {
                    set_cursor_hook(lua, &sh, table_name, kind, handler)
                })?,
            )?;
        }
        api.set("annotation", annotation)
    }
}

const CURSOR_HOOKS: [(&str, &str); 2] = [
    ("on_enter", "_rift_enter_handlers"),
    ("on_leave", "_rift_leave_handlers"),
];

type Shared = Rc<RefCell<LuaSharedState>>;

fn bind_handler(
    lua: &Lua,
    sh: &Shared,
    kind: String,
    verb: String,
    handler: LuaFunction,
) -> LuaResult<()> {
    let key = format!("{kind}\u{0}{verb}");
    let handlers: LuaTable = lua.globals().get("_rift_action_handlers")?;
    handlers.set(key, LuaHost::callback_entry(lua, sh, handler)?)?;
    let owner = sh.borrow().current_plugin.clone();
    sh.borrow_mut()
        .mutations
        .push(PluginMutation::RegisterAnnotationAction {
            kind,
            verb,
            command: None,
            owner,
        });
    Ok(())
}

fn bind_command(
    lua: &Lua,
    sh: &Shared,
    kind: String,
    verb: String,
    command: String,
) -> LuaResult<()> {
    let owner = LuaHost::resource_owner(
        lua,
        sh,
        "_rift_annotation_bindings",
        &format!("{kind}\u{0}{verb}"),
    )?;
    sh.borrow_mut()
        .mutations
        .push(PluginMutation::RegisterAnnotationAction {
            kind,
            verb,
            command: Some(command),
            owner,
        });
    Ok(())
}

fn on_action(
    lua: &Lua,
    sh: &Shared,
    kind: String,
    verb: String,
    target: LuaValue,
) -> LuaResult<()> {
    const API: &str = "rift.annotation.on_action";
    match target {
        LuaValue::Function(handler) => bind_handler(lua, sh, kind, verb, handler),
        LuaValue::String(text) => {
            let id = text.to_str()?.to_string();
            let Ok(resolved) = actions_api::resolve_action(lua, API, &id) else {
                return bind_command(lua, sh, kind, verb, id);
            };
            let action = parse_action(API, &resolved)?;
            let queue = Rc::clone(sh);
            let run = lua.create_function(move |_, _: LuaMultiValue| {
                queue
                    .borrow_mut()
                    .mutations
                    .push(PluginMutation::ExecAction(action.clone()));
                Ok(())
            })?;
            bind_handler(lua, sh, kind, verb, run)
        }
        other => Err(LuaError::RuntimeError(format!(
            "{API}: handler must be a function, an action id or a command, got {}",
            other.type_name()
        ))),
    }
}

fn register_kind(lua: &Lua, sh: &Shared, kind: String, opts: &LuaTable) -> LuaResult<()> {
    let presentation = build_presentation(opts)?;
    let description: Option<String> = opts.get("description").ok().flatten();
    let owner = LuaHost::resource_owner(lua, sh, "_rift_annotation_kinds", &kind)?;
    sh.borrow_mut()
        .mutations
        .push(PluginMutation::RegisterKindDefaults {
            kind,
            presentation,
            description,
            owner,
        });
    Ok(())
}

fn set_cursor_hook(
    lua: &Lua,
    sh: &Shared,
    table_name: &str,
    kind: String,
    handler: LuaFunction,
) -> LuaResult<()> {
    let handlers: LuaTable = lua.globals().get(table_name)?;
    handlers.set(kind, LuaHost::callback_entry(lua, sh, handler)?)?;
    Ok(())
}
