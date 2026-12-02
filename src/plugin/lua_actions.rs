use super::{parse_action, registered_commands, LuaSharedState};
use crate::plugin::PluginMutation;
use mlua::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const ACTION_FIELDS: [&str; 10] = [
    "id",
    "run",
    "desc",
    "args",
    "keys",
    "command",
    "kind",
    "touches",
    "repeatable",
    "no_undo_group",
];

const NARGS: [&str; 5] = ["0", "1", "*", "?", "+"];
const COMPLETE_TYPES: [&str; 2] = ["file", "dir"];

fn error(message: impl Into<String>) -> LuaError {
    LuaError::RuntimeError(message.into())
}

fn current_plugin(shared: &RefCell<LuaSharedState>) -> Option<String> {
    shared.borrow().current_plugin.clone()
}

fn string_list(value: LuaValue, what: &str) -> LuaResult<Vec<String>> {
    match value {
        LuaValue::String(text) => Ok(vec![text.to_str()?.to_string()]),
        LuaValue::Table(table) => table.sequence_values::<String>().collect(),
        other => Err(error(format!(
            "{what} must be a string or a list of strings, got {}",
            other.type_name()
        ))),
    }
}

fn validated_modes(value: LuaValue) -> LuaResult<Vec<String>> {
    let modes = string_list(value, "modes")?;
    if modes.is_empty() {
        return Err(error("modes must not be empty"));
    }
    for mode in &modes {
        if crate::keymap::KeyContext::from_mode(mode).is_none() {
            return Err(error(format!("unknown mode \"{mode}\"")));
        }
    }
    Ok(modes)
}

fn validated_keys(keys: &str) -> LuaResult<()> {
    crate::key::notation::parse_key_sequence(keys)
        .map(|_| ())
        .ok_or_else(|| error(format!("invalid key sequence \"{keys}\"")))
}

fn registered_action(lua: &Lua, id: &str) -> LuaResult<Option<LuaTable>> {
    let actions: LuaTable = lua.globals().get("_rift_actions")?;
    actions.get::<Option<LuaTable>>(id)
}

pub(super) fn resolve_action(lua: &Lua, api: &str, id: &str) -> LuaResult<String> {
    if registered_action(lua, id)?.is_some() {
        return Ok(format!("plugin:{id}"));
    }
    parse_action(api, id)?;
    Ok(id.to_string())
}

fn forget_keymap(lua: &Lua, plugin: &str, mode: &str, keys: &str) -> LuaResult<bool> {
    let keymaps: LuaTable = lua.globals().get("_rift_plugin_keymaps")?;
    let Some(list) = keymaps.get::<Option<LuaTable>>(plugin)? else {
        return Ok(false);
    };
    let kept = lua.create_table()?;
    let mut found = false;
    for entry in list.sequence_values::<LuaTable>() {
        let entry = entry?;
        if entry.get::<String>("mode")? == mode && entry.get::<String>("keys")? == keys {
            found = true;
        } else {
            kept.push(entry)?;
        }
    }
    keymaps.set(plugin, kept)?;
    Ok(found)
}

fn remember_keymap(lua: &Lua, plugin: &str, mode: &str, keys: &str) -> LuaResult<()> {
    forget_keymap(lua, plugin, mode, keys)?;
    let keymaps: LuaTable = lua.globals().get("_rift_plugin_keymaps")?;
    let list = if let Some(list) = keymaps.get::<Option<LuaTable>>(plugin)? {
        list
    } else {
        let list = lua.create_table()?;
        keymaps.set(plugin, list.clone())?;
        list
    };
    let entry = lua.create_table()?;
    entry.set("mode", mode)?;
    entry.set("keys", keys)?;
    list.push(entry)
}

fn mode_short(mode: &str) -> Option<&'static str> {
    context_mode(crate::keymap::KeyContext::from_mode(mode)?)
}

const fn context_mode(context: crate::keymap::KeyContext) -> Option<&'static str> {
    use crate::keymap::KeyContext;
    match context {
        KeyContext::Global => Some("g"),
        KeyContext::Normal => Some("n"),
        KeyContext::Insert => Some("i"),
        KeyContext::Command => Some("c"),
        KeyContext::Search => Some("s"),
        KeyContext::Terminal => Some("t"),
        KeyContext::TerminalNormal => Some("tn"),
        KeyContext::Visual => Some("v"),
        KeyContext::OperatorPending => Some("o"),
        KeyContext::Buffer(_) => None,
    }
}

fn map_rows(lua: &Lua) -> LuaResult<LuaTable> {
    if let Some(rows) = lua.globals().get::<Option<LuaTable>>("_rift_map_rows")? {
        return Ok(rows);
    }
    let rows = lua.create_table()?;
    lua.globals().set("_rift_map_rows", rows.clone())?;
    Ok(rows)
}

fn record_map_row(
    lua: &Lua,
    mode: &str,
    keys: &str,
    action: &str,
    desc: Option<&str>,
    owner: Option<&str>,
) -> LuaResult<()> {
    let Some(short) = mode_short(mode) else {
        return Ok(());
    };
    let row = lua.create_table()?;
    row.set("mode", short)?;
    row.set("keys", keys)?;
    row.set(
        "rhs",
        if action.starts_with("plugin:mapfn#") {
            "function"
        } else {
            action
        },
    )?;
    row.set("desc", desc)?;
    row.set("owner", owner.unwrap_or("user"))?;
    map_rows(lua)?.set(format!("{short}\u{0}{keys}"), row)
}

fn forget_map_row(lua: &Lua, mode: &str, keys: &str) -> LuaResult<()> {
    if let Some(short) = mode_short(mode) {
        map_rows(lua)?.set(format!("{short}\u{0}{keys}"), LuaNil)?;
    }
    Ok(())
}

fn map_list(lua: &Lua, mode: Option<String>, opts: Option<LuaTable>) -> LuaResult<LuaTable> {
    if let Some(opts) = opts {
        if let Some(pair) = opts.pairs::<String, LuaValue>().next() {
            return Err(error(format!(
                "rift.map.list: option \"{}\" is not supported yet",
                pair?.0
            )));
        }
    }
    let wanted = match mode {
        Some(mode) => {
            Some(mode_short(&mode).ok_or_else(|| error(format!("unknown mode \"{mode}\"")))?)
        }
        None => None,
    };
    let mut rows: Vec<(String, String, LuaTable)> = Vec::new();
    for pair in map_rows(lua)?.pairs::<String, LuaTable>() {
        let (_, row) = pair?;
        rows.push((row.get("keys")?, row.get("mode")?, row));
    }
    for &(contexts, keys, action, desc) in crate::keymap::defaults::DEFAULT_BINDINGS {
        for &context in contexts {
            let Some(short) = context_mode(context) else {
                continue;
            };
            if rows.iter().any(|(k, m, _)| k == keys && m == short) {
                continue;
            }
            let row = lua.create_table()?;
            row.set("mode", short)?;
            row.set("keys", keys)?;
            row.set("rhs", action)?;
            row.set("desc", desc)?;
            row.set("owner", "default")?;
            rows.push((keys.to_string(), short.to_string(), row));
        }
    }
    rows.retain(|(_, short, _)| wanted.is_none_or(|wanted| wanted == short));
    rows.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    lua.create_sequence_from(rows.into_iter().map(|(_, _, row)| row))
}

fn map_set(
    lua: &Lua,
    shared: &RefCell<LuaSharedState>,
    next_id: &Cell<u64>,
    (modes, keys, rhs, opts): (LuaValue, String, LuaValue, Option<LuaTable>),
) -> LuaResult<()> {
    let modes = validated_modes(modes)?;
    validated_keys(&keys)?;
    let mut kind: Option<String> = None;
    let mut desc: Option<String> = None;
    if let Some(opts) = &opts {
        for pair in opts.pairs::<String, LuaValue>() {
            let (key, value) = pair?;
            match key.as_str() {
                "desc" => desc = Some(String::from_lua(value, lua)?),
                "kind" => kind = Some(String::from_lua(value, lua)?),
                "buf" | "expr" | "nowait" => {
                    return Err(error(format!("map option \"{key}\" is not supported yet")));
                }
                other => return Err(error(format!("unknown map option \"{other}\""))),
            }
        }
    }
    let plugin = current_plugin(shared);
    let action = match rhs {
        LuaValue::String(text) => resolve_action(lua, "rift.map.set", &text.to_str()?)?,
        LuaValue::Function(callback) => {
            let id = format!("mapfn#{}", next_id.get());
            next_id.set(next_id.get() + 1);
            let entry = lua.create_table()?;
            entry.set("fn", callback)?;
            if let Some(plugin) = &plugin {
                entry.set("plugin", plugin.as_str())?;
            }
            let actions: LuaTable = lua.globals().get("_rift_actions")?;
            actions.set(id.as_str(), entry)?;
            format!("plugin:{id}")
        }
        other => {
            return Err(error(format!(
                "map rhs must be an action id or a function, got {}",
                other.type_name()
            )));
        }
    };
    if let Some(kind) = kind {
        shared
            .borrow_mut()
            .mutations
            .push(PluginMutation::MapKeyKind { kind, keys, action });
        return Ok(());
    }
    for mode in modes {
        if let Some(plugin) = &plugin {
            remember_keymap(lua, plugin, &mode, &keys)?;
        }
        record_map_row(
            lua,
            &mode,
            &keys,
            &action,
            desc.as_deref(),
            plugin.as_deref(),
        )?;
        shared.borrow_mut().mutations.push(PluginMutation::MapKey {
            mode,
            keys: keys.clone(),
            action: action.clone(),
        });
    }
    Ok(())
}

fn map_del(
    lua: &Lua,
    shared: &RefCell<LuaSharedState>,
    (modes, keys, opts): (LuaValue, String, Option<LuaTable>),
) -> LuaResult<()> {
    let modes = validated_modes(modes)?;
    validated_keys(&keys)?;
    let mut kind: Option<String> = None;
    if let Some(opts) = &opts {
        for pair in opts.pairs::<String, LuaValue>() {
            let (key, value) = pair?;
            if key == "kind" {
                kind = Some(String::from_lua(value, lua)?);
            } else {
                return Err(error(format!("unknown map option \"{key}\"")));
            }
        }
    }
    if let Some(kind) = kind {
        shared
            .borrow_mut()
            .mutations
            .push(PluginMutation::UnmapKeyKind { kind, keys });
        return Ok(());
    }
    let plugin = current_plugin(shared);
    for mode in modes {
        if let Some(plugin) = &plugin {
            if !forget_keymap(lua, plugin, &mode, &keys)? {
                return Err(error(format!("no mapping of yours for {mode} {keys}")));
            }
        }
        forget_map_row(lua, &mode, &keys)?;
        shared
            .borrow_mut()
            .mutations
            .push(PluginMutation::UnmapKey {
                mode,
                keys: keys.clone(),
            });
    }
    Ok(())
}

fn action_run(
    lua: &Lua,
    shared: &RefCell<LuaSharedState>,
    (id, args, callback): (String, Option<LuaTable>, Option<LuaFunction>),
) -> LuaResult<()> {
    if callback.is_some() {
        return Err(error("rift.action.run callbacks are not supported yet"));
    }
    let mut full = id;
    if let Some(args) = args {
        for arg in args.sequence_values::<LuaValue>() {
            let arg = match arg? {
                LuaValue::String(text) => text.to_str()?.to_string(),
                LuaValue::Integer(number) => number.to_string(),
                LuaValue::Number(number) => number.to_string(),
                other => {
                    return Err(error(format!(
                        "action arguments must be strings or numbers, got {}",
                        other.type_name()
                    )));
                }
            };
            full.push(':');
            full.push_str(&arg);
        }
    }
    let action = resolve_action(lua, "rift.action.run", &full)?;
    let parsed = parse_action("rift.action.run", &action)?;
    shared
        .borrow_mut()
        .mutations
        .push(PluginMutation::ExecAction(parsed));
    Ok(())
}

fn builtin_action_rows(lua: &Lua, rows: &LuaTable, wanted: &dyn Fn(&str) -> bool) -> LuaResult<()> {
    for spec in crate::action::table::ACTIONS {
        if !wanted(spec.id) {
            continue;
        }
        let row = lua.create_table()?;
        row.set("id", spec.id)?;
        row.set(
            "args",
            lua.create_sequence_from(spec.args.iter().map(|arg| arg.name()))?,
        )?;
        row.set("operation", spec.op)?;
        row.set("description", spec.doc)?;
        rows.push(row)?;
    }
    for (kind, actions) in crate::action::table::KIND_ACTIONS {
        for spec in *actions {
            if !wanted(spec.id) {
                continue;
            }
            let row = lua.create_table()?;
            row.set("id", spec.id)?;
            row.set("args", lua.create_table()?)?;
            row.set("kind", *kind)?;
            row.set("operation", spec.op)?;
            row.set("description", spec.doc)?;
            rows.push(row)?;
        }
    }
    Ok(())
}

fn action_list(lua: &Lua, prefix: Option<&str>) -> LuaResult<LuaTable> {
    let rows = lua.create_table()?;
    let wanted = |id: &str| prefix.is_none_or(|prefix| id.starts_with(prefix));
    builtin_action_rows(lua, &rows, &wanted)?;
    let actions: LuaTable = lua.globals().get("_rift_actions")?;
    let mut ids = Vec::new();
    for pair in actions.pairs::<String, LuaTable>() {
        let (id, entry) = pair?;
        if !id.starts_with("map#") && !id.starts_with("mapfn#") && wanted(&id) {
            ids.push((id, entry));
        }
    }
    ids.sort_by(|a, b| a.0.cmp(&b.0));
    for (id, entry) in ids {
        let row = lua.create_table()?;
        row.set("id", id)?;
        row.set(
            "args",
            entry
                .get::<Option<LuaTable>>("args")?
                .map_or_else(|| lua.create_table(), Ok)?,
        )?;
        row.set("operation", "plugin")?;
        row.set("description", entry.get::<Option<String>>("description")?)?;
        row.set("owner", entry.get::<Option<String>>("plugin")?)?;
        rows.push(row)?;
    }
    Ok(rows)
}

fn ensure_unowned(
    lua: &Lua,
    table: &str,
    key: &str,
    plugin: Option<&str>,
    what: &str,
) -> LuaResult<()> {
    let registry: LuaTable = lua.globals().get(table)?;
    if let Some(existing) = registry.get::<Option<LuaTable>>(key)? {
        let owner = existing.get::<Option<String>>("plugin")?;
        if owner.as_deref() != plugin {
            return Err(error(format!(
                "{what} \"{key}\" is already registered by {}",
                owner.as_deref().unwrap_or("user")
            )));
        }
    }
    Ok(())
}

fn register_command(
    lua: &Lua,
    plugin: Option<&str>,
    name: &str,
    run: &LuaFunction,
    desc: Option<String>,
    complete: Option<String>,
) -> LuaResult<()> {
    if name.is_empty() || name.contains(char::is_whitespace) {
        return Err(error(format!("invalid command name \"{name}\"")));
    }
    ensure_unowned(lua, "_rift_commands", name, plugin, "command")?;
    let target = run.clone();
    let wrapper = lua.create_function(move |lua, args: LuaTable| {
        let ctx = lua.create_table()?;
        ctx.set("args", args)?;
        target.call::<()>(ctx)
    })?;
    let entry = lua.create_table()?;
    entry.set("fn", wrapper)?;
    entry.set("description", desc.unwrap_or_default())?;
    if let Some(complete) = complete {
        entry.set("arg_type", complete)?;
    }
    if let Some(plugin) = plugin {
        entry.set("plugin", plugin)?;
    }
    let commands: LuaTable = lua.globals().get("_rift_commands")?;
    commands.set(name, entry)
}

fn command_spec(lua: &Lua, spec: &LuaTable) -> LuaResult<(String, Option<String>)> {
    let mut name = None;
    let mut complete = None;
    for pair in spec.pairs::<String, LuaValue>() {
        let (key, value) = pair?;
        match key.as_str() {
            "name" => name = Some(String::from_lua(value, lua)?),
            "nargs" => {
                let nargs = String::from_lua(value, lua)?;
                if !NARGS.contains(&nargs.as_str()) {
                    return Err(error(format!("invalid nargs \"{nargs}\"")));
                }
            }
            "complete" => {
                let kind = String::from_lua(value, lua)?;
                if !COMPLETE_TYPES.contains(&kind.as_str()) {
                    return Err(error(format!(
                        "command completion \"{kind}\" is not supported yet"
                    )));
                }
                complete = Some(kind);
            }
            "bang" | "range" | "count" => {
                if bool::from_lua(value, lua)? {
                    return Err(error(format!(
                        "command option \"{key}\" is not supported yet"
                    )));
                }
            }
            other => return Err(error(format!("unknown command option \"{other}\""))),
        }
    }
    let name = name.ok_or_else(|| error("command needs a name"))?;
    Ok((name, complete))
}

fn action_register(
    lua: &Lua,
    shared: &RefCell<LuaSharedState>,
    next_id: &Cell<u64>,
    spec: &LuaTable,
) -> LuaResult<()> {
    for pair in spec.pairs::<String, LuaValue>() {
        let (key, value) = pair?;
        if !ACTION_FIELDS.contains(&key.as_str()) {
            return Err(error(format!("unknown action field \"{key}\"")));
        }
        match key.as_str() {
            "kind" => {
                if String::from_lua(value, lua)? != "action" {
                    return Err(error(
                        "action kinds other than \"action\" are not supported yet",
                    ));
                }
            }
            "touches" | "repeatable" | "no_undo_group" => {
                let set = match value {
                    LuaValue::Boolean(flag) => flag,
                    other => !other.is_nil(),
                };
                if set {
                    return Err(error(format!(
                        "action field \"{key}\" is not supported yet"
                    )));
                }
            }
            _ => {}
        }
    }
    let id: String = spec
        .get::<Option<String>>("id")?
        .ok_or_else(|| error("action needs an id"))?;
    let run: LuaFunction = spec
        .get::<Option<LuaFunction>>("run")?
        .ok_or_else(|| error("action needs a run function"))?;
    let plugin = current_plugin(shared);
    let owner = plugin.as_deref().unwrap_or("user");
    if !id
        .strip_prefix(owner)
        .is_some_and(|rest| rest.starts_with('.') && rest.len() > 1)
    {
        return Err(error(format!(
            "action id \"{id}\" must start with \"{owner}.\""
        )));
    }
    ensure_unowned(lua, "_rift_actions", &id, plugin.as_deref(), "action")?;
    let desc = spec.get::<Option<String>>("desc")?;
    let command = spec.get::<Option<LuaTable>>("command")?;
    let command = command.map(|spec| command_spec(lua, &spec)).transpose()?;
    let keys = spec.get::<Option<LuaTable>>("keys")?;
    let entry = lua.create_table()?;
    entry.set("fn", run.clone())?;
    if let Some(desc) = &desc {
        entry.set("description", desc.as_str())?;
    }
    if let Some(args) = spec.get::<Option<LuaTable>>("args")? {
        entry.set("args", args)?;
    }
    if let Some(plugin) = &plugin {
        entry.set("plugin", plugin.as_str())?;
    }
    let actions: LuaTable = lua.globals().get("_rift_actions")?;
    actions.set(id.as_str(), entry)?;
    if let Some((name, complete)) = command {
        register_command(lua, plugin.as_deref(), &name, &run, desc, complete)?;
    }
    if let Some(keys) = keys {
        for binding in keys.sequence_values::<LuaTable>() {
            let binding = binding?;
            let modes: LuaValue = binding.get("modes")?;
            let sequence: String = binding
                .get::<Option<String>>("keys")?
                .ok_or_else(|| error("key binding needs keys"))?;
            let opts = lua.create_table()?;
            if let Some(kind) = binding.get::<Option<String>>("kind")? {
                opts.set("kind", kind)?;
            }
            let rhs = LuaValue::String(lua.create_string(&id)?);
            map_set(lua, shared, next_id, (modes, sequence, rhs, Some(opts)))?;
        }
    }
    Ok(())
}

fn action_del(lua: &Lua, shared: &RefCell<LuaSharedState>, id: &str) -> LuaResult<()> {
    let Some(entry) = registered_action(lua, id)? else {
        return Err(error(format!("no registered action \"{id}\"")));
    };
    let owner = entry.get::<Option<String>>("plugin")?;
    let caller = current_plugin(shared);
    if caller.is_some() && owner != caller {
        return Err(error(format!(
            "action \"{id}\" belongs to {}",
            owner.as_deref().unwrap_or("user")
        )));
    }
    let actions: LuaTable = lua.globals().get("_rift_actions")?;
    actions.set(id, LuaNil)
}

pub(super) fn register(
    lua: &Lua,
    api: &LuaTable,
    shared: &Rc<RefCell<LuaSharedState>>,
) -> LuaResult<()> {
    let next_id = Rc::new(Cell::new(1_u64));
    register_map(lua, api, shared, &next_id)?;
    register_action(lua, api, shared, &next_id)?;
    register_cmd(lua, api, shared)
}

fn register_map(
    lua: &Lua,
    api: &LuaTable,
    shared: &Rc<RefCell<LuaSharedState>>,
    next_id: &Rc<Cell<u64>>,
) -> LuaResult<()> {
    let map = lua.create_table()?;
    let sh = Rc::clone(shared);
    let ids = Rc::clone(next_id);
    map.set(
        "set",
        lua.create_function(
            move |lua, args: (LuaValue, String, LuaValue, Option<LuaTable>)| {
                map_set(lua, &sh, &ids, args)
            },
        )?,
    )?;
    let sh = Rc::clone(shared);
    map.set(
        "del",
        lua.create_function(move |lua, args: (LuaValue, String, Option<LuaTable>)| {
            map_del(lua, &sh, args)
        })?,
    )?;
    map.set(
        "list",
        lua.create_function(|lua, (mode, opts): (Option<String>, Option<LuaTable>)| {
            map_list(lua, mode, opts)
        })?,
    )?;
    api.set("map", map)?;
    Ok(())
}

fn register_action(
    lua: &Lua,
    api: &LuaTable,
    shared: &Rc<RefCell<LuaSharedState>>,
    next_id: &Rc<Cell<u64>>,
) -> LuaResult<()> {
    let action = lua.create_table()?;
    let sh = Rc::clone(shared);
    action.set(
        "run",
        lua.create_function(
            move |lua, args: (String, Option<LuaTable>, Option<LuaFunction>)| {
                action_run(lua, &sh, args)
            },
        )?,
    )?;
    action.set(
        "list",
        lua.create_function(move |lua, prefix: Option<String>| {
            action_list(lua, prefix.as_deref())
        })?,
    )?;
    let sh = Rc::clone(shared);
    let ids = Rc::clone(next_id);
    action.set(
        "register",
        lua.create_function(move |lua, spec: LuaTable| action_register(lua, &sh, &ids, &spec))?,
    )?;
    let sh = Rc::clone(shared);
    action.set(
        "del",
        lua.create_function(move |lua, id: String| action_del(lua, &sh, &id))?,
    )?;
    api.set("action", action)?;
    Ok(())
}

fn register_cmd(lua: &Lua, api: &LuaTable, shared: &Rc<RefCell<LuaSharedState>>) -> LuaResult<()> {
    let cmd = lua.create_table()?;
    let sh = Rc::clone(shared);
    cmd.set(
        "run",
        lua.create_function(move |_, (line, callback): (String, Option<LuaFunction>)| {
            if callback.is_some() {
                return Err(error("rift.cmd.run callbacks are not supported yet"));
            }
            let action = parse_action("rift.cmd.run", &format!("editor:run:{line}"))?;
            sh.borrow_mut()
                .mutations
                .push(PluginMutation::ExecAction(action));
            Ok(())
        })?,
    )?;
    cmd.set(
        "list",
        lua.create_function(|lua, ()| {
            let rows = lua.create_table()?;
            for (name, description, _) in registered_commands(lua) {
                let row = lua.create_table()?;
                row.set("name", name)?;
                row.set("description", description)?;
                rows.push(row)?;
            }
            Ok(rows)
        })?,
    )?;
    let sh = Rc::clone(shared);
    cmd.set(
        "register",
        lua.create_function(
            move |lua, (name, run, opts): (String, LuaFunction, Option<LuaTable>)| {
                let mut desc = None;
                let mut complete = None;
                if let Some(opts) = opts {
                    let spec = lua.create_table()?;
                    spec.set("name", name.as_str())?;
                    for pair in opts.pairs::<String, LuaValue>() {
                        let (key, value) = pair?;
                        match key.as_str() {
                            "desc" => desc = Some(String::from_lua(value, lua)?),
                            _ => spec.set(key, value)?,
                        }
                    }
                    complete = command_spec(lua, &spec)?.1;
                }
                let plugin = current_plugin(&sh);
                register_command(lua, plugin.as_deref(), &name, &run, desc, complete)
            },
        )?,
    )?;
    api.set("cmd", cmd)?;
    Ok(())
}
