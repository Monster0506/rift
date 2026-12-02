use super::{LuaSharedState, PluginMutation};
use crate::notification::NotificationType;
use crate::plugin::api_decl::API;
use mlua::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

type Shared = Rc<RefCell<LuaSharedState>>;

const API_LEVEL: i64 = 1;
const OVERRIDES_KEY: &str = "rift.overrides";
const LOG_LEVELS: [&str; 4] = ["debug", "info", "warn", "error"];
const FILETYPE_UNSUPPORTED: [&str; 4] = ["filename", "glob", "shebang", "content"];

fn error(message: impl Into<String>) -> LuaError {
    LuaError::RuntimeError(message.into())
}

fn register_version(lua: &Lua, api: &LuaTable) -> LuaResult<()> {
    let version = lua.create_table()?;
    let mut parts = env!("CARGO_PKG_VERSION")
        .split('.')
        .map(|part| part.parse::<i64>().unwrap_or(0));
    version.set("major", parts.next().unwrap_or(0))?;
    version.set("minor", parts.next().unwrap_or(0))?;
    version.set("patch", parts.next().unwrap_or(0))?;
    version.set("string", env!("CARGO_PKG_VERSION"))?;
    api.set("version", version)?;
    api.set("api_level", API_LEVEL)
}

fn overrides(lua: &Lua) -> LuaResult<LuaTable> {
    if let Some(table) = lua.named_registry_value::<Option<LuaTable>>(OVERRIDES_KEY)? {
        return Ok(table);
    }
    let table = lua.create_table()?;
    lua.set_named_registry_value(OVERRIDES_KEY, table.clone())?;
    Ok(table)
}

fn declaration(name: &str) -> Option<(&'static str, &'static str)> {
    API.iter().find(|(declared, _)| *declared == name).copied()
}

fn describe(lua: &Lua, name: &str, layer: &str) -> LuaResult<LuaTable> {
    let row = lua.create_table()?;
    row.set("name", name)?;
    row.set("layer", layer)?;
    row.set("available", true)?;
    let owner = overrides(lua)?.get::<Option<String>>(name)?;
    row.set("overridden", owner.is_some())?;
    row.set("override_owner", owner)?;
    Ok(row)
}

fn register_api(lua: &Lua, api: &LuaTable, shared: &Shared) -> LuaResult<()> {
    let table = lua.create_table()?;
    table.set(
        "list",
        lua.create_function(|lua, prefix: Option<String>| {
            let rows = lua.create_table()?;
            for &(name, layer) in API.iter() {
                if prefix
                    .as_deref()
                    .is_none_or(|prefix| name.starts_with(prefix))
                {
                    rows.push(describe(lua, name, layer)?)?;
                }
            }
            Ok(rows)
        })?,
    )?;
    table.set(
        "describe",
        lua.create_function(|lua, name: String| match declaration(&name) {
            Some((name, layer)) => Ok(Some(describe(lua, name, layer)?)),
            None => Ok(None),
        })?,
    )?;
    api.set("api", table)?;

    api.set(
        "help",
        lua.create_function(|lua, name: Option<String>| match name {
            None => Ok(format!(
                "{} functions declared; try rift.api.list(prefix)",
                API.len()
            )),
            Some(name) => {
                let (name, layer) = declaration(&name)
                    .ok_or_else(|| error(format!("rift.help: no function named \"{name}\"")))?;
                let state = if overrides(lua)?.get::<Option<String>>(name)?.is_some() {
                    ", overridden"
                } else {
                    ""
                };
                Ok(format!("rift.{name} ({layer} layer{state})"))
            }
        })?,
    )?;

    let sh = Rc::clone(shared);
    let root = api.clone();
    api.set(
        "override",
        lua.create_function(move |lua, (name, replacement): (String, LuaFunction)| {
            if let Some(plugin) = sh.borrow().current_plugin.as_deref() {
                return Err(error(format!(
                    "rift.override is user-only (called by plugin \"{plugin}\")"
                )));
            }
            match declaration(&name) {
                Some((_, "Lua")) => {}
                Some(_) => {
                    return Err(error(format!(
                    "rift.override: \"{name}\" is a Rust-layer function and cannot be overridden"
                )))
                }
                None => {
                    return Err(error(format!(
                        "rift.override: no function named \"{name}\""
                    )))
                }
            }
            let mut target = root.clone();
            let mut segments = name.split('.').peekable();
            while let Some(segment) = segments.next() {
                if segments.peek().is_none() {
                    target.raw_set(segment, replacement.clone())?;
                } else {
                    target = target.get(segment)?;
                }
            }
            overrides(lua)?.set(name, "user")
        })?,
    )
}

fn parse_level(level: &str) -> LuaResult<usize> {
    LOG_LEVELS
        .iter()
        .position(|candidate| *candidate == level)
        .ok_or_else(|| error(format!("unknown log level \"{level}\"")))
}

fn register_log(lua: &Lua, api: &LuaTable, shared: &Shared) -> LuaResult<()> {
    let log = lua.create_table()?;
    let sh = Rc::clone(shared);
    let write = lua.create_function(move |_, (level, message): (String, String)| {
        let rank = parse_level(&level)?;
        let level = match rank {
            2 => NotificationType::Warning,
            3 => NotificationType::Error,
            _ => NotificationType::Info,
        };
        if rank == 0 {
            return Ok(());
        }
        sh.borrow_mut()
            .mutations
            .push(PluginMutation::Log { message, level });
        Ok(())
    })?;
    log.set("write", write.clone())?;
    for level in LOG_LEVELS {
        let write = write.clone();
        log.set(
            level,
            lua.create_function(move |lua, (message, args): (String, LuaMultiValue)| {
                let text = if args.is_empty() {
                    message
                } else {
                    let string: LuaTable = lua.globals().get("string")?;
                    let format: LuaFunction = string.get("format")?;
                    let mut all = vec![LuaValue::String(lua.create_string(&message)?)];
                    all.extend(args);
                    format.call::<String>(LuaMultiValue::from_vec(all))?
                };
                write.call::<()>((level, text))
            })?,
        )?;
    }
    api.set("log", log)
}

fn register_notify(lua: &Lua, api: &LuaTable, shared: &Shared) -> LuaResult<()> {
    let sh = Rc::clone(shared);
    api.set(
        "notify",
        lua.create_function(
            move |_, (message, level, opts): (String, Option<String>, Option<LuaTable>)| {
                let mut message = message;
                if let Some(opts) = opts {
                    for field in ["timeout_ms", "id"] {
                        if opts.get::<LuaValue>(field)? != LuaValue::Nil {
                            return Err(error(format!(
                                "rift.notify: option {field} is not supported yet"
                            )));
                        }
                    }
                    if let Some(title) = opts.get::<Option<String>>("title")? {
                        message = format!("{title}: {message}");
                    }
                }
                let mutation = match level.as_deref().unwrap_or("info") {
                    "debug" => PluginMutation::Log {
                        message,
                        level: NotificationType::Info,
                    },
                    "info" => PluginMutation::Notify {
                        message,
                        level: NotificationType::Info,
                    },
                    "warn" => PluginMutation::Notify {
                        message,
                        level: NotificationType::Warning,
                    },
                    "error" => PluginMutation::Notify {
                        message,
                        level: NotificationType::Error,
                    },
                    "success" => PluginMutation::Notify {
                        message,
                        level: NotificationType::Success,
                    },
                    other => {
                        return Err(error(format!(
                            "rift.notify: unknown level \"{other}\"; expected debug, info, warn, error or success"
                        )));
                    }
                };
                sh.borrow_mut().mutations.push(mutation);
                Ok(())
            },
        )?,
    )
}

fn list_of_strings(value: LuaValue, what: &str) -> LuaResult<Vec<String>> {
    match value {
        LuaValue::String(text) => Ok(vec![text.to_str()?.to_string()]),
        LuaValue::Table(table) => table.sequence_values::<String>().collect(),
        other => Err(error(format!(
            "{what} must be a string or a list of strings, got {}",
            other.type_name()
        ))),
    }
}

fn register_filetype(lua: &Lua, api: &LuaTable, shared: &Shared) -> LuaResult<()> {
    let filetype = lua.create_table()?;
    let sh = Rc::clone(shared);
    filetype.set(
        "register",
        lua.create_function(move |_, spec: LuaTable| {
            for key in FILETYPE_UNSUPPORTED {
                if !spec.get::<LuaValue>(key)?.is_nil() {
                    return Err(error(format!(
                        "rift.filetype.register: matcher \"{key}\" is not supported yet"
                    )));
                }
            }
            let lang: String = spec
                .get::<Option<String>>("lang")?
                .ok_or_else(|| error("rift.filetype.register needs lang"))?;
            let ext = spec.get::<LuaValue>("ext")?;
            if ext.is_nil() {
                return Err(error("rift.filetype.register needs ext"));
            }
            for ext in list_of_strings(ext, "ext")? {
                sh.borrow_mut()
                    .mutations
                    .push(PluginMutation::RegisterFiletype {
                        ext,
                        lang_name: lang.clone(),
                    });
            }
            Ok(())
        })?,
    )?;
    register_filetype_queries(lua, &filetype, shared)?;
    api.set("filetype", filetype)?;

    let grammar = lua.create_table()?;
    let sh = Rc::clone(shared);
    grammar.set(
        "register",
        lua.create_function(
            move |_, (lang_name, so_path, fn_name): (String, String, String)| {
                sh.borrow_mut()
                    .mutations
                    .push(PluginMutation::RegisterGrammar {
                        lang_name,
                        so_path,
                        fn_name,
                    });
                Ok(())
            },
        )?,
    )?;
    api.set("grammar", grammar)
}

#[cfg(feature = "treesitter")]
fn register_filetype_queries(lua: &Lua, filetype: &LuaTable, shared: &Shared) -> LuaResult<()> {
    let sh = Rc::clone(shared);
    filetype.set(
        "detect",
        lua.create_function(move |_, (path, lines): (String, Option<LuaValue>)| {
            if lines.is_some_and(|lines| !lines.is_nil()) {
                return Err(error(
                    "rift.filetype.detect: content-based detection is not supported yet",
                ));
            }
            Ok(sh
                .borrow()
                .language_loader
                .language_name_for_file(std::path::Path::new(&path)))
        })?,
    )?;
    let sh = Rc::clone(shared);
    filetype.set(
        "list",
        lua.create_function(move |_, ()| Ok(sh.borrow().language_loader.available_languages()))?,
    )
}

#[cfg(not(feature = "treesitter"))]
fn register_filetype_queries(lua: &Lua, filetype: &LuaTable, _shared: &Shared) -> LuaResult<()> {
    filetype.set(
        "detect",
        lua.create_function(|_, _: LuaMultiValue| -> LuaResult<Option<String>> { Ok(None) })?,
    )?;
    filetype.set("list", lua.create_function(|lua, ()| lua.create_table())?)
}

pub(super) fn register(lua: &Lua, api: &LuaTable, shared: &Shared) -> LuaResult<()> {
    register_version(lua, api)?;
    register_api(lua, api, shared)?;
    register_log(lua, api, shared)?;
    register_notify(lua, api, shared)?;
    register_filetype(lua, api, shared)
}
