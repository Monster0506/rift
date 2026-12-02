use super::{events_api, handles_api, opts_target, LuaSharedState};
use mlua::prelude::*;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

type Shared = Rc<RefCell<LuaSharedState>>;

const DEFINE_FIELDS: [&str; 7] = [
    "name", "type", "default", "scope", "desc", "choices", "merge",
];
const MAX_DEPTH: usize = 32;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Boolean,
    Integer,
    Number,
    String,
    Enum,
    Path,
    Color,
    Table,
}

impl Kind {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "boolean" => Self::Boolean,
            "integer" => Self::Integer,
            "number" => Self::Number,
            "string" => Self::String,
            "enum" => Self::Enum,
            "path" => Self::Path,
            "color" => Self::Color,
            "table" => Self::Table,
            _ => return None,
        })
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Boolean => "boolean",
            Self::Integer => "integer",
            Self::Number => "number",
            Self::String => "string",
            Self::Enum => "enum",
            Self::Path => "path",
            Self::Color => "color",
            Self::Table => "table",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Global,
    Buf,
}

impl Scope {
    const fn name(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Buf => "buf",
        }
    }
}

struct Definition {
    owner: String,
    kind: Kind,
    default: LuaValue,
    scope: Scope,
    desc: String,
    choices: Vec<String>,
    deep: bool,
}

#[derive(Default)]
pub(super) struct PluginOptions {
    defs: BTreeMap<String, Definition>,
    values: HashMap<String, LuaValue>,
    buf_values: HashMap<(String, u64), LuaValue>,
    config: HashMap<String, LuaValue>,
}

fn error(message: impl Into<String>) -> LuaError {
    LuaError::RuntimeError(message.into())
}

fn copy_value(lua: &Lua, value: &LuaValue, depth: usize) -> LuaResult<LuaValue> {
    match value {
        LuaValue::Table(table) => Ok(LuaValue::Table(copy_table(lua, table, depth)?)),
        other => Ok(other.clone()),
    }
}

fn copy_table(lua: &Lua, table: &LuaTable, depth: usize) -> LuaResult<LuaTable> {
    if depth > MAX_DEPTH {
        return Err(error("option value is nested too deeply"));
    }
    let copy = lua.create_table()?;
    for pair in table.pairs::<LuaValue, LuaValue>() {
        let (key, value) = pair?;
        copy.set(key, copy_value(lua, &value, depth + 1)?)?;
    }
    Ok(copy)
}

fn merge_tables(lua: &Lua, base: &LuaTable, over: &LuaTable, depth: usize) -> LuaResult<LuaTable> {
    let merged = copy_table(lua, base, depth)?;
    for pair in over.pairs::<LuaValue, LuaValue>() {
        let (key, value) = pair?;
        let existing = merged.get::<LuaValue>(key.clone())?;
        let value = match (&existing, &value) {
            (LuaValue::Table(base), LuaValue::Table(over))
                if base.raw_len() == 0 && over.raw_len() == 0 =>
            {
                LuaValue::Table(merge_tables(lua, base, over, depth + 1)?)
            }
            _ => copy_value(lua, &value, depth + 1)?,
        };
        merged.set(key, value)?;
    }
    Ok(merged)
}

fn validate(
    lua: &Lua,
    name: &str,
    kind: Kind,
    choices: &[String],
    value: &LuaValue,
) -> LuaResult<LuaValue> {
    let mismatch = || {
        error(format!(
            "option \"{name}\" expects {}, got {}",
            kind.name(),
            value.type_name()
        ))
    };
    match (kind, value) {
        (Kind::Boolean, LuaValue::Boolean(_))
        | (Kind::Integer, LuaValue::Integer(_))
        | (Kind::Number, LuaValue::Integer(_) | LuaValue::Number(_))
        | (Kind::String | Kind::Path | Kind::Color, LuaValue::String(_)) => Ok(value.clone()),
        (Kind::Integer, LuaValue::Number(_)) => i64::from_lua(value.clone(), lua)
            .map(LuaValue::Integer)
            .map_err(|_| mismatch()),
        (Kind::Enum, LuaValue::String(text)) => {
            let text = text.to_str()?;
            if choices.iter().any(|choice| choice.as_str() == &*text) {
                Ok(value.clone())
            } else {
                Err(error(format!(
                    "option \"{name}\" must be one of: {}",
                    choices.join(", ")
                )))
            }
        }
        (Kind::Table, LuaValue::Table(table)) => Ok(LuaValue::Table(copy_table(lua, table, 0)?)),
        _ => Err(mismatch()),
    }
}

fn configured_value(
    lua: &Lua,
    name: &str,
    def: &Definition,
    value: &LuaValue,
) -> LuaResult<LuaValue> {
    let value = validate(lua, name, def.kind, &def.choices, value)?;
    if def.deep {
        if let (LuaValue::Table(base), LuaValue::Table(over)) = (&def.default, &value) {
            return Ok(LuaValue::Table(merge_tables(lua, base, over, 0)?));
        }
    }
    Ok(value)
}

fn scope_option(opts: Option<&LuaTable>) -> LuaResult<Option<Scope>> {
    let Some(opts) = opts else {
        return Ok(None);
    };
    match opts.get::<Option<String>>("scope")?.as_deref() {
        None => Ok(None),
        Some("global") => Ok(Some(Scope::Global)),
        Some("buf") => Ok(Some(Scope::Buf)),
        Some(other) => Err(error(format!("unknown option scope \"{other}\""))),
    }
}

fn target_buf(shared: &Shared, scope: Scope, opts: Option<&LuaTable>) -> LuaResult<Option<u64>> {
    let requested = scope_option(opts)?;
    if scope == Scope::Global || requested == Some(Scope::Global) {
        return Ok(None);
    }
    opts_target(shared, opts).map(Some)
}

fn fire(lua: &Lua, shared: &Shared, name: &str, buf: Option<u64>) -> LuaResult<()> {
    let ev = lua.create_table()?;
    ev.set("name", name)?;
    if let Some(buf) = buf {
        ev.set("buf", handles_api::buf_value(lua, buf)?)?;
    }
    events_api::deliver(lua, shared, "OptionSet", &ev)
}

fn owner_of(shared: &Shared) -> String {
    shared
        .borrow()
        .current_plugin
        .clone()
        .unwrap_or_else(|| "user".to_owned())
}

fn parse_choices(value: LuaValue) -> LuaResult<Vec<String>> {
    let LuaValue::Table(table) = value else {
        return Err(error("option choices must be a list of strings"));
    };
    table
        .sequence_values::<LuaValue>()
        .map(|choice| match choice? {
            LuaValue::String(text) => Ok(text.to_str()?.to_string()),
            other => Err(error(format!(
                "option choices must be strings, got {}",
                other.type_name()
            ))),
        })
        .collect()
}

struct Parsed {
    name: Option<String>,
    kind: Option<Kind>,
    default: Option<LuaValue>,
    scope: Scope,
    desc: String,
    choices: Option<Vec<String>>,
    deep: bool,
}

fn parse_define(lua: &Lua, spec: &LuaTable) -> LuaResult<Parsed> {
    let mut parsed = Parsed {
        name: None,
        kind: None,
        default: None,
        scope: Scope::Global,
        desc: String::new(),
        choices: None,
        deep: false,
    };
    for pair in spec.pairs::<String, LuaValue>() {
        let (key, value) = pair?;
        if !DEFINE_FIELDS.contains(&key.as_str()) {
            return Err(error(format!("unknown option field \"{key}\"")));
        }
        match key.as_str() {
            "name" => parsed.name = Some(String::from_lua(value, lua)?),
            "type" => {
                let text = String::from_lua(value, lua)?;
                parsed.kind = Some(
                    Kind::parse(&text)
                        .ok_or_else(|| error(format!("unknown option type \"{text}\"")))?,
                );
            }
            "default" => parsed.default = Some(value),
            "scope" => {
                parsed.scope = match String::from_lua(value, lua)?.as_str() {
                    "global" => Scope::Global,
                    "buf" => Scope::Buf,
                    "win" => return Err(error("option scope \"win\" is not supported yet")),
                    other => return Err(error(format!("unknown option scope \"{other}\""))),
                };
            }
            "desc" => parsed.desc = String::from_lua(value, lua)?,
            "choices" => parsed.choices = Some(parse_choices(value)?),
            _ => {
                parsed.deep = match String::from_lua(value, lua)?.as_str() {
                    "shallow" => false,
                    "deep" => true,
                    other => return Err(error(format!("unknown merge mode \"{other}\""))),
                };
            }
        }
    }
    Ok(parsed)
}

pub(super) fn define(lua: &Lua, shared: &Shared, spec: &LuaTable) -> LuaResult<()> {
    let parsed = parse_define(lua, spec)?;
    let name = parsed.name.ok_or_else(|| error("option needs a name"))?;
    let kind = parsed
        .kind
        .ok_or_else(|| error(format!("option \"{name}\" needs a type")))?;
    let default = parsed
        .default
        .filter(|value| !value.is_nil())
        .ok_or_else(|| error(format!("option \"{name}\" needs a default")))?;
    let owner = owner_of(shared);
    if !name
        .strip_prefix(owner.as_str())
        .is_some_and(|rest| rest.starts_with('.') && rest.len() > 1)
    {
        return Err(error(format!(
            "option name \"{name}\" must start with \"{owner}.\""
        )));
    }
    if kind == Kind::Enum && parsed.choices.as_ref().is_none_or(Vec::is_empty) {
        return Err(error(format!("enum option \"{name}\" needs choices")));
    }
    if kind != Kind::Enum && parsed.choices.is_some() {
        return Err(error(format!(
            "option \"{name}\" has choices but is not an enum"
        )));
    }
    if parsed.deep && kind != Kind::Table {
        return Err(error(format!(
            "option \"{name}\" cannot merge deeply: it is not a table"
        )));
    }
    if super::options_api::is_builtin(&name) {
        return Err(error(format!("option \"{name}\" is a built-in option")));
    }
    let choices = parsed.choices.unwrap_or_default();
    let default = validate(lua, &name, kind, &choices, &default)?;
    let mut guard = shared.borrow_mut();
    let store = &mut guard.plugin_options;
    if let Some(existing) = store.defs.get(&name) {
        if existing.owner != owner {
            return Err(error(format!(
                "option \"{name}\" is already defined by {}",
                existing.owner
            )));
        }
    }
    let def = Definition {
        owner,
        kind,
        default,
        scope: parsed.scope,
        desc: parsed.desc,
        choices,
        deep: parsed.deep,
    };
    store.values.remove(&name);
    store.buf_values.retain(|(option, _), _| option != &name);
    if let Some(configured) = store.config.get(&name) {
        let value = configured_value(lua, &name, &def, configured)?;
        store.values.insert(name.clone(), value);
    }
    store.defs.insert(name, def);
    Ok(())
}

pub(super) fn get(
    lua: &Lua,
    shared: &Shared,
    name: &str,
    opts: Option<&LuaTable>,
) -> LuaResult<Option<LuaValue>> {
    let scope = {
        let s = shared.borrow();
        let store = &s.plugin_options;
        match store.defs.get(name) {
            Some(def) => def.scope,
            None => {
                return store
                    .config
                    .get(name)
                    .map(|value| copy_value(lua, value, 0))
                    .transpose();
            }
        }
    };
    let buf = target_buf(shared, scope, opts)?;
    let s = shared.borrow();
    let store = &s.plugin_options;
    let Some(def) = store.defs.get(name) else {
        return Ok(None);
    };
    let stored = buf
        .and_then(|buf| store.buf_values.get(&(name.to_owned(), buf)))
        .or_else(|| store.values.get(name))
        .unwrap_or(&def.default);
    copy_value(lua, stored, 0).map(Some)
}

enum Target {
    Defined(Kind, Vec<String>, Scope),
    Configured,
    Unknown,
}

pub(super) fn set(
    lua: &Lua,
    shared: &Shared,
    name: &str,
    value: &LuaValue,
    opts: Option<&LuaTable>,
) -> LuaResult<bool> {
    let target = {
        let s = shared.borrow();
        let store = &s.plugin_options;
        match store.defs.get(name) {
            Some(def) => Target::Defined(def.kind, def.choices.clone(), def.scope),
            None if store.config.contains_key(name) => Target::Configured,
            None => Target::Unknown,
        }
    };
    if matches!(target, Target::Unknown) {
        return Ok(false);
    }
    if value.is_nil() {
        return Err(error(format!(
            "option \"{name}\" cannot be set to nil; use rift.opt.reset"
        )));
    }
    let fired_buf = match target {
        Target::Defined(kind, choices, scope) => {
            let stored = validate(lua, name, kind, &choices, value)?;
            let buf = target_buf(shared, scope, opts)?;
            let mut s = shared.borrow_mut();
            if let Some(buf) = buf {
                s.plugin_options
                    .buf_values
                    .insert((name.to_owned(), buf), stored);
            } else {
                s.plugin_options.values.insert(name.to_owned(), stored);
            }
            buf
        }
        Target::Configured | Target::Unknown => {
            let stored = copy_value(lua, value, 0)?;
            shared
                .borrow_mut()
                .plugin_options
                .config
                .insert(name.to_owned(), stored);
            None
        }
    };
    fire(lua, shared, name, fired_buf)?;
    Ok(true)
}

pub(super) fn reset(
    lua: &Lua,
    shared: &Shared,
    name: &str,
    opts: Option<&LuaTable>,
) -> LuaResult<bool> {
    let scope = {
        let s = shared.borrow();
        let store = &s.plugin_options;
        match store.defs.get(name) {
            Some(def) => Some(def.scope),
            None if store.config.contains_key(name) => None,
            None => return Ok(false),
        }
    };
    let buf = match scope {
        Some(scope) => target_buf(shared, scope, opts)?,
        None => None,
    };
    {
        let mut s = shared.borrow_mut();
        let store = &mut s.plugin_options;
        match (scope, buf) {
            (Some(_), Some(buf)) => {
                store.buf_values.remove(&(name.to_owned(), buf));
            }
            (Some(_), None) => {
                store.values.remove(name);
            }
            (None, _) => {
                store.config.remove(name);
            }
        }
    }
    fire(lua, shared, name, buf)?;
    Ok(true)
}

pub(super) fn remove_owner(shared: &Shared, plugin: &str) {
    let mut guard = shared.borrow_mut();
    let store = &mut guard.plugin_options;
    let owned: Vec<String> = store
        .defs
        .iter()
        .filter(|(_, def)| def.owner == plugin)
        .map(|(name, _)| name.clone())
        .collect();
    for name in owned {
        store.defs.remove(&name);
        store.values.remove(&name);
        store.buf_values.retain(|(option, _), _| option != &name);
    }
}

pub(super) fn is_defined(shared: &Shared, name: &str) -> bool {
    let s = shared.borrow();
    s.plugin_options.defs.contains_key(name) || s.plugin_options.config.contains_key(name)
}

pub(super) fn owned_names(shared: &Shared, plugin: &str) -> Vec<String> {
    shared
        .borrow()
        .plugin_options
        .defs
        .iter()
        .filter(|(_, def)| def.owner == plugin)
        .map(|(name, _)| name.clone())
        .collect()
}

pub(super) fn declared_keys(shared: &Shared, plugin: &str) -> Vec<String> {
    let prefix = format!("{plugin}.");
    owned_names(shared, plugin)
        .into_iter()
        .filter_map(|name| name.strip_prefix(prefix.as_str()).map(str::to_owned))
        .collect()
}

pub(super) fn configure(lua: &Lua, shared: &Shared, name: &str, value: &LuaValue) -> LuaResult<()> {
    let stored = copy_value(lua, value, 0)?;
    let mut guard = shared.borrow_mut();
    let store = &mut guard.plugin_options;
    if let Some(def) = store.defs.get(name) {
        let effective = configured_value(lua, name, def, &stored)?;
        store.values.insert(name.to_owned(), effective);
    }
    store.config.insert(name.to_owned(), stored);
    Ok(())
}

pub(super) fn resolved_table(lua: &Lua, shared: &Shared, plugin: &str) -> LuaResult<LuaTable> {
    let prefix = format!("{plugin}.");
    let resolved = lua.create_table()?;
    let s = shared.borrow();
    let store = &s.plugin_options;
    for (name, def) in &store.defs {
        let Some(key) = name.strip_prefix(prefix.as_str()) else {
            continue;
        };
        if def.owner != plugin {
            continue;
        }
        let value = store.values.get(name).unwrap_or(&def.default);
        resolved.set(key, copy_value(lua, value, 0)?)?;
    }
    Ok(resolved)
}

pub(super) fn rows(lua: &Lua, shared: &Shared) -> LuaResult<Vec<(String, LuaTable)>> {
    let s = shared.borrow();
    let mut rows = Vec::new();
    for (name, def) in &s.plugin_options.defs {
        let row = lua.create_table()?;
        row.set("name", name.as_str())?;
        row.set("type", def.kind.name())?;
        row.set("default", copy_value(lua, &def.default, 0)?)?;
        row.set("scope", def.scope.name())?;
        row.set("desc", def.desc.as_str())?;
        row.set("owner", def.owner.as_str())?;
        if def.kind == Kind::Enum {
            row.set(
                "choices",
                lua.create_sequence_from(def.choices.iter().map(String::as_str))?,
            )?;
        }
        if def.deep {
            row.set("merge", "deep")?;
        }
        rows.push((name.clone(), row));
    }
    Ok(rows)
}
