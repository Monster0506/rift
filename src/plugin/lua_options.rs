use super::{events_api, opts_target, plugin_options_api, setting_value_to_lua, LuaSharedState};
use crate::command_line::settings::resolver::SettingsResolver;
use crate::document::definitions::DocumentOptions;
use crate::document::DocumentId;
use crate::plugin::PluginMutation;
use crate::state::UserSettings;
use mlua::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

type Resolver = SettingsResolver<DocumentOptions, UserSettings>;
type Shared = Rc<RefCell<LuaSharedState>>;

const LIST_FIELDS: [&str; 3] = ["prefix", "scope", "owner"];

fn new_resolver() -> Resolver {
    SettingsResolver::new(
        crate::document::definitions::create_document_settings_registry(),
        crate::state::definitions::create_settings_registry(),
    )
}

pub(super) fn is_builtin(name: &str) -> bool {
    new_resolver().canonical_name(name).is_some()
}

fn set_builtin(
    sh: &Shared,
    resolver: &Resolver,
    api: &str,
    name: String,
    value_str: String,
    opts: Option<&LuaTable>,
) -> LuaResult<()> {
    let buf = opts_target(sh, opts)?;
    let mut guard = sh.borrow_mut();
    let s = &mut *guard;
    let local = resolver.is_local(&name);
    let mut scratch = DocumentOptions::default();
    let options = s
        .bufs
        .get_mut(&buf)
        .map_or(&mut scratch, |snap| &mut snap.options);
    resolver
        .set(&name, Some(&value_str), options, &mut s.user_settings)
        .map_err(|e| LuaError::RuntimeError(format!("{api} '{name}': {}", e.message)))?;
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
}

fn get_builtin(
    lua: &Lua,
    sh: &Shared,
    resolver: &Resolver,
    name: &str,
    opts: Option<&LuaTable>,
) -> LuaResult<LuaValue> {
    let buf = opts_target(sh, opts)?;
    let s = sh.borrow();
    let default_options;
    let options = if let Some(snap) = s.snapshot(buf) {
        &snap.options
    } else {
        default_options = DocumentOptions::default();
        &default_options
    };
    let value = resolver
        .get(name, options, &s.user_settings)
        .ok_or_else(|| LuaError::RuntimeError(format!("rift.opt.get: unknown option '{name}'")))?;
    setting_value_to_lua(lua, &value)
}

fn reset_builtin(
    sh: &Shared,
    resolver: &Resolver,
    name: String,
    opts: Option<&LuaTable>,
) -> LuaResult<()> {
    let default = resolver
        .get(&name, &DocumentOptions::default(), &UserSettings::new())
        .ok_or_else(|| {
            LuaError::RuntimeError(format!("rift.opt.reset: unknown option '{name}'"))
        })?;
    set_builtin(
        sh,
        resolver,
        "rift.opt.reset",
        name,
        default.to_display_string(),
        opts,
    )
}

fn list(
    lua: &Lua,
    sh: &Shared,
    resolver: &Resolver,
    opts: Option<&LuaTable>,
) -> LuaResult<LuaTable> {
    let mut prefix = None;
    let mut scope = None;
    let mut owner = None;
    if let Some(opts) = opts {
        for pair in opts.pairs::<String, LuaValue>() {
            let (key, value) = pair?;
            if !LIST_FIELDS.contains(&key.as_str()) {
                return Err(LuaError::RuntimeError(format!(
                    "unknown option list field \"{key}\""
                )));
            }
            let text = String::from_lua(value, lua)?;
            match key.as_str() {
                "prefix" => prefix = Some(text),
                "scope" => scope = Some(text),
                _ => owner = Some(text),
            }
        }
    }
    let mut rows = plugin_options_api::rows(lua, sh)?;
    for (info, local) in resolver.describe(&DocumentOptions::default(), &UserSettings::new()) {
        let row = lua.create_table()?;
        row.set("name", info.name)?;
        row.set("type", info.type_name)?;
        row.set("default", setting_value_to_lua(lua, &info.default)?)?;
        row.set("scope", if local { "buf" } else { "global" })?;
        row.set("desc", info.description)?;
        if !info.choices.is_empty() {
            row.set(
                "choices",
                lua.create_sequence_from(info.choices.iter().copied())?,
            )?;
        }
        rows.push((info.name.to_owned(), row));
    }
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    let result = lua.create_table()?;
    for (name, row) in rows {
        let wanted = prefix
            .as_ref()
            .is_none_or(|prefix| name.starts_with(prefix))
            && scope
                .as_ref()
                .is_none_or(|scope| row.get::<String>("scope").is_ok_and(|have| &have == scope))
            && owner.as_ref().is_none_or(|owner| {
                row.get::<Option<String>>("owner")
                    .ok()
                    .flatten()
                    .is_some_and(|have| &have == owner)
            });
        if wanted {
            result.push(row)?;
        }
    }
    Ok(result)
}

pub(super) fn register(lua: &Lua, api: &LuaTable, shared: &Shared) -> LuaResult<()> {
    let resolver = Rc::new(new_resolver());
    let opt = lua.create_table()?;

    {
        let sh = Rc::clone(shared);
        let resolver = Rc::clone(&resolver);
        let get = lua.create_function(move |lua, (name, opts): (String, Option<LuaTable>)| {
            if let Some(value) = plugin_options_api::get(lua, &sh, &name, opts.as_ref())? {
                return Ok(value);
            }
            get_builtin(lua, &sh, &resolver, &name, opts.as_ref())
        })?;
        opt.set("get", get)?;
    }

    {
        let sh = Rc::clone(shared);
        let resolver = Rc::clone(&resolver);
        let set = lua.create_function(
            move |lua, (name, value, opts): (String, LuaValue, Option<LuaTable>)| {
                if plugin_options_api::set(lua, &sh, &name, &value, opts.as_ref())? {
                    return Ok(());
                }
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
                set_builtin(
                    &sh,
                    &resolver,
                    "rift.opt.set",
                    name,
                    value_str,
                    opts.as_ref(),
                )
            },
        )?;
        opt.set("set", set)?;
    }

    {
        let sh = Rc::clone(shared);
        let resolver = Rc::clone(&resolver);
        let reset = lua.create_function(move |lua, (name, opts): (String, Option<LuaTable>)| {
            if plugin_options_api::reset(lua, &sh, &name, opts.as_ref())? {
                return Ok(());
            }
            reset_builtin(&sh, &resolver, name, opts.as_ref())
        })?;
        opt.set("reset", reset)?;
    }

    {
        let sh = Rc::clone(shared);
        let resolver = Rc::clone(&resolver);
        let list = lua.create_function(move |lua, opts: Option<LuaTable>| {
            list(lua, &sh, &resolver, opts.as_ref())
        })?;
        opt.set("list", list)?;
    }

    {
        let sh = Rc::clone(shared);
        let define = lua.create_function(move |lua, spec: LuaTable| {
            plugin_options_api::define(lua, &sh, &spec)
        })?;
        opt.set("define", define)?;
    }

    {
        let sh = Rc::clone(shared);
        let resolver = Rc::clone(&resolver);
        let on_change =
            lua.create_function(move |lua, (name, callback): (String, LuaFunction)| {
                let canonical = if plugin_options_api::is_defined(&sh, &name) {
                    name
                } else {
                    resolver.canonical_name(&name).ok_or_else(|| {
                        LuaError::RuntimeError(format!(
                            "rift.opt.on_change: unknown option '{name}'"
                        ))
                    })?
                };
                let filter = lua.create_table()?;
                filter.set("name", canonical)?;
                events_api::on(
                    lua,
                    &sh,
                    ("OptionSet".to_owned(), callback, Some(filter)),
                    false,
                )
            })?;
        opt.set("on_change", on_change)?;
    }

    api.set("opt", opt)?;
    Ok(())
}
