use super::{LuaHost, LuaSharedState};
use crate::action::{Action, EditorAction};
use crate::plugin::PluginMutation;
use mlua::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

impl LuaHost {
    pub(super) fn resource_owner(
        lua: &Lua,
        shared: &RefCell<LuaSharedState>,
        registry: &str,
        key: &str,
    ) -> LuaResult<Option<String>> {
        let owner = shared.borrow().current_plugin.clone();
        let entries: LuaTable = lua.globals().get(registry)?;
        let entry = lua.create_table()?;
        entry.set("plugin", owner.as_deref())?;
        entries.set(key, entry)?;
        Ok(owner)
    }

    pub(super) fn register_registries(lua: &Lua) -> LuaResult<()> {
        lua.globals().set("_rift_commands", lua.create_table()?)?;
        lua.globals().set("_rift_actions", lua.create_table()?)
    }
}

fn mode_entry_action(name: &str) -> LuaResult<EditorAction> {
    Ok(match name {
        "normal" => EditorAction::EnterNormalMode,
        "insert" => EditorAction::EnterInsertMode,
        "replace" => EditorAction::EnterReplaceMode,
        "visual" => EditorAction::EnterVisualChar,
        "visual_line" => EditorAction::EnterVisualLine,
        "visual_block" => EditorAction::EnterVisualBlock,
        "command" => EditorAction::EnterCommandMode,
        "search" => EditorAction::EnterSearchMode,
        "rename" | "operator_pending" => {
            return Err(LuaError::RuntimeError(format!(
                "rift.mode.set: {name} cannot be entered directly"
            )))
        }
        other => {
            return Err(LuaError::RuntimeError(format!(
                "rift.mode.set: unknown mode \"{other}\""
            )))
        }
    })
}

pub(super) fn register_mode(
    lua: &Lua,
    api: &LuaTable,
    shared: &Rc<RefCell<LuaSharedState>>,
) -> LuaResult<()> {
    let sh = Rc::clone(shared);
    let get_mode = lua.create_function(move |_, ()| Ok(sh.borrow().mode.clone()))?;
    let mode = lua.create_table()?;
    mode.set("get", get_mode)?;
    let sh = Rc::clone(shared);
    let set_mode =
        lua.create_function(move |_, (name, callback): (String, Option<LuaFunction>)| {
            if callback.is_some() {
                return Err(LuaError::RuntimeError(
                    "rift.mode.set callbacks are not supported yet".into(),
                ));
            }
            let action = mode_entry_action(&name)?;
            sh.borrow_mut()
                .mutations
                .push(PluginMutation::ExecAction(Action::Editor(action)));
            Ok(())
        })?;
    mode.set("set", set_mode)?;
    api.set("mode", mode)
}
