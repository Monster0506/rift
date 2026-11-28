use super::{opts_target, setting_value_to_lua, LuaSharedState};
use crate::document::DocumentId;
use crate::plugin::PluginMutation;
use mlua::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

pub(super) fn register(
    lua: &Lua,
    api: &LuaTable,
    shared: &Rc<RefCell<LuaSharedState>>,
) -> LuaResult<()> {
    let resolver = Rc::new(
        crate::command_line::settings::resolver::SettingsResolver::new(
            crate::document::definitions::create_document_settings_registry(),
            crate::state::definitions::create_settings_registry(),
        ),
    );
    let opt = lua.create_table()?;

    {
        let sh = Rc::clone(shared);
        let resolver = Rc::clone(&resolver);
        let get = lua.create_function(move |lua, (name, opts): (String, Option<LuaTable>)| {
            let buf = opts_target(&sh, opts.as_ref())?;
            let s = sh.borrow();
            let default_options;
            let options = if let Some(snap) = s.snapshot(buf) {
                &snap.options
            } else {
                default_options = crate::document::definitions::DocumentOptions::default();
                &default_options
            };
            let value = resolver
                .get(&name, options, &s.user_settings)
                .ok_or_else(|| {
                    LuaError::RuntimeError(format!("rift.opt.get: unknown option '{name}'"))
                })?;
            setting_value_to_lua(lua, &value)
        })?;
        opt.set("get", get)?;
    }

    {
        let sh = Rc::clone(shared);
        let resolver = Rc::clone(&resolver);
        let set = lua.create_function(
            move |_, (name, value, opts): (String, LuaValue, Option<LuaTable>)| {
                let value_str = match &value {
                    LuaValue::Boolean(b) => b.to_string(),
                    LuaValue::Integer(n) => n.to_string(),
                    LuaValue::Number(n) => n.to_string(),
                    LuaValue::String(s) => s.to_str()?.to_string(),
                    _ => {
                        return Err(LuaError::RuntimeError(format!(
                            "rift.opt.set '{name}': value must be a boolean, number or string"
                        )));
                    }
                };
                let buf = opts_target(&sh, opts.as_ref())?;
                let mut guard = sh.borrow_mut();
                let s = &mut *guard;
                let local = resolver.is_local(&name);
                let mut scratch = crate::document::definitions::DocumentOptions::default();
                let options = s
                    .bufs
                    .get_mut(&buf)
                    .map_or(&mut scratch, |snap| &mut snap.options);
                resolver
                    .set(&name, Some(&value_str), options, &mut s.user_settings)
                    .map_err(|e| {
                        LuaError::RuntimeError(format!("rift.opt.set '{name}': {}", e.message))
                    })?;
                if local {
                    s.diverged.insert(buf);
                } else {
                    s.synced.user_settings = None;
                }
                let buf = local.then(|| DocumentId::new(buf));
                s.mutations.push(PluginMutation::SetOption {
                    buf,
                    name,
                    value: value_str,
                });
                Ok(())
            },
        )?;
        opt.set("set", set)?;
    }

    api.set("opt", opt)?;
    Ok(())
}
