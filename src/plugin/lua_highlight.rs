use super::{parse_style, LuaSharedState};
use crate::layer::CellStyle;
use crate::plugin::PluginMutation;
use mlua::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

type Shared = Rc<RefCell<LuaSharedState>>;

pub(super) fn register(lua: &Lua, api: &LuaTable, shared: &Shared) -> LuaResult<()> {
    let hl = lua.create_table()?;
    register_groups(lua, &hl, shared)?;
    api.set("highlight", hl)
}

fn register_groups(lua: &Lua, hl: &LuaTable, shared: &Shared) -> LuaResult<()> {
    {
        let sh = Rc::clone(shared);
        let f = lua.create_function(move |_, (group, style): (String, LuaTable)| {
            let group = group_name(&group)?;
            let style = cell_style(parse_style(&style)?);
            let mut s = sh.borrow_mut();
            s.user_settings.set_highlight_override(&group, Some(style));
            s.synced.user_settings = None;
            s.mutations.push(PluginMutation::SetHighlightGroup {
                name: group,
                style: Some(style),
            });
            Ok(())
        })?;
        hl.set("set", f)?;
    }

    {
        let sh = Rc::clone(shared);
        let f = lua.create_function(move |lua, group: String| {
            let style = sh
                .borrow()
                .user_settings
                .syntax_colors()
                .and_then(|c| c.get_style(&group));
            style.map(|s| style_table(lua, s)).transpose()
        })?;
        hl.set("get", f)?;
    }

    {
        let sh = Rc::clone(shared);
        let f = lua.create_function(move |_, group: Option<String>| {
            let mut s = sh.borrow_mut();
            let mutation = if let Some(group) = group {
                let group = group_name(&group)?;
                s.user_settings.set_highlight_override(&group, None);
                PluginMutation::SetHighlightGroup {
                    name: group,
                    style: None,
                }
            } else {
                s.user_settings.clear_highlight_overrides();
                PluginMutation::ResetHighlightGroups
            };
            s.synced.user_settings = None;
            s.mutations.push(mutation);
            Ok(())
        })?;
        hl.set("reset", f)?;
    }

    {
        let sh = Rc::clone(shared);
        let f = lua.create_function(move |_, ()| {
            let s = sh.borrow();
            let mut names: Vec<String> = s
                .user_settings
                .syntax_colors()
                .map_or_default(|c| c.names().map(str::to_string).collect());
            names.sort();
            Ok(names)
        })?;
        hl.set("groups", f)?;
    }

    Ok(())
}

pub(super) fn group_name(group: &str) -> LuaResult<String> {
    let trimmed = group.trim().trim_start_matches('@');
    if trimmed.is_empty() {
        return Err(LuaError::RuntimeError(
            "highlight group name must not be empty".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

const fn cell_style(s: crate::annotations::presentation::StyleOverride) -> CellStyle {
    CellStyle {
        fg: s.fg,
        bg: s.bg,
        attrs: s.attrs,
    }
}

fn style_table(lua: &Lua, style: CellStyle) -> LuaResult<LuaTable> {
    let t = lua.create_table()?;
    if let Some(fg) = style.fg {
        t.set("fg", fg.name())?;
    }
    if let Some(bg) = style.bg {
        t.set("bg", bg.name())?;
    }
    for (name, flag) in crate::layer::CellAttrs::NAMED {
        if style.attrs.union(flag) == style.attrs {
            t.set(name, true)?;
        }
    }
    Ok(t)
}
