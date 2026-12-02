use super::handles_api::{buf_value, BufArg};
use super::{parse_action, registered_commands, LuaSharedState};
use crate::document::DocumentId;
use crate::key::notation::{format_key, parse_key_sequence};
use crate::plugin::PluginMutation;
use mlua::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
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

fn normalized_keys(keys: &str) -> LuaResult<String> {
    parse_key_sequence(keys)
        .map(|sequence| sequence.into_iter().map(format_key).collect())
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

#[derive(Default)]
struct MapOpts {
    buf: Option<DocumentId>,
    kind: Option<String>,
    desc: Option<String>,
    args: Option<LuaTable>,
    expr: bool,
    nowait: bool,
}

impl MapOpts {
    fn parse(
        lua: &Lua,
        shared: &RefCell<LuaSharedState>,
        opts: Option<LuaTable>,
        setting: bool,
    ) -> LuaResult<Self> {
        let mut parsed = Self::default();
        if let Some(opts) = opts {
            for pair in opts.pairs::<String, LuaValue>() {
                let (key, value) = pair?;
                match key.as_str() {
                    "buf" => {
                        let BufArg(id) = BufArg::from_lua(value, lua)?;
                        let state = shared.borrow();
                        if !state.bufs.contains_key(&id) || state.closing.contains(&id) {
                            return Err(error(format!("no open buffer {id}")));
                        }
                        parsed.buf = Some(DocumentId::new(id));
                    }
                    "kind" => parsed.kind = Some(String::from_lua(value, lua)?),
                    "desc" if setting => parsed.desc = Some(String::from_lua(value, lua)?),
                    "args" if setting => parsed.args = Some(LuaTable::from_lua(value, lua)?),
                    "expr" if setting => parsed.expr = map_bool(&key, &value)?,
                    "nowait" if setting => parsed.nowait = map_bool(&key, &value)?,
                    _ => return Err(error(format!("unknown map option \"{key}\""))),
                }
            }
        }
        if parsed.buf.is_some() && parsed.kind.is_some() {
            return Err(error("map options buf and kind are mutually exclusive"));
        }
        Ok(parsed)
    }

    fn slot(&self, mode: &str, keys: &str) -> String {
        if let Some(kind) = &self.kind {
            format!("kind:{kind}\0{keys}")
        } else if let Some(buf) = self.buf {
            format!("buf:{buf}\0{mode}\0{keys}")
        } else {
            format!("{mode}\0{keys}")
        }
    }
}

fn map_bool(key: &str, value: &LuaValue) -> LuaResult<bool> {
    match value {
        LuaValue::Boolean(value) => Ok(*value),
        _ => Err(error(format!("map option \"{key}\" must be a boolean"))),
    }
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

fn owner_maps(lua: &Lua, owner: &str) -> LuaResult<LuaTable> {
    let maps: LuaTable = lua.globals().get("_rift_plugin_keymaps")?;
    if let Some(rows) = maps.get::<Option<LuaTable>>(owner)? {
        return Ok(rows);
    }
    let rows = lua.create_table()?;
    maps.set(owner, rows.clone())?;
    Ok(rows)
}

fn delete_map_row(lua: &Lua, maps: &LuaTable, slot: &str) -> LuaResult<Option<LuaTable>> {
    let row: Option<LuaTable> = maps.get(slot)?;
    if let Some(row) = &row {
        if let Some(id) = row.get::<Option<String>>("anonymous")? {
            let actions: LuaTable = lua.globals().get("_rift_actions")?;
            actions.set(id, LuaNil)?;
        }
        maps.set(slot, LuaNil)?;
    }
    Ok(row)
}

fn unmap_row(shared: &RefCell<LuaSharedState>, row: &LuaTable) -> LuaResult<()> {
    let keys = row.get("keys")?;
    let name: String = row.get("owner")?;
    let mut state = shared.borrow_mut();
    let owner = state.plugin_origins.get(&name).copied();
    let mutation = if let Some(kind) = row.get::<Option<String>>("kind")? {
        PluginMutation::UnmapKeyKind { kind, keys, owner }
    } else {
        PluginMutation::UnmapKey {
            mode: row.get("mode")?,
            keys,
            buf: row.get::<Option<u64>>("buf_id")?.map(DocumentId::new),
            owner,
        }
    };
    state.mutations.push(mutation);
    Ok(())
}

fn remove_rows(
    lua: &Lua,
    rows: &LuaTable,
    buf: Option<u64>,
    mut removed: impl FnMut(&LuaTable) -> LuaResult<()>,
) -> LuaResult<()> {
    let mut slots = Vec::new();
    for pair in rows.pairs::<String, LuaTable>() {
        let (slot, row) = pair?;
        if buf.is_none() || row.get::<Option<u64>>("buf_id")? == buf {
            slots.push(slot);
        }
    }
    for slot in slots {
        if let Some(row) = delete_map_row(lua, rows, &slot)? {
            removed(&row)?;
        }
    }
    Ok(())
}

pub(super) fn forget_buffer_maps(lua: &Lua, buf: u64) -> LuaResult<()> {
    let maps: LuaTable = lua.globals().get("_rift_plugin_keymaps")?;
    for rows in maps.pairs::<String, LuaTable>() {
        remove_rows(lua, &rows?.1, Some(buf), |_| Ok(()))?;
    }
    Ok(())
}

type MapRows = BTreeMap<(String, String), ((bool, bool, u64), LuaTable)>;

fn map_list(
    lua: &Lua,
    shared: &RefCell<LuaSharedState>,
    mode: Option<&str>,
    opts: Option<LuaTable>,
) -> LuaResult<LuaTable> {
    let opts = MapOpts::parse(lua, shared, opts, false)?;
    let wanted = mode
        .map(|mode| mode_short(mode).ok_or_else(|| error(format!("unknown mode \"{mode}\""))))
        .transpose()?;
    let mut rows = MapRows::new();
    if opts.kind.is_none() {
        for &(contexts, keys, action, desc) in crate::keymap::defaults::DEFAULT_BINDINGS {
            for &context in contexts {
                if let Some(mode) =
                    context_mode(context).filter(|&mode| wanted.is_none_or(|w| w == mode))
                {
                    let row = lua.create_table()?;
                    row.set("mode", mode)?;
                    row.set("keys", keys)?;
                    row.set("rhs", action)?;
                    row.set("desc", desc)?;
                    row.set("owner", "default")?;
                    rows.insert(
                        (normalized_keys(keys)?, mode.to_owned()),
                        ((false, false, 0), row),
                    );
                }
            }
        }
    }
    let maps: LuaTable = lua.globals().get("_rift_plugin_keymaps")?;
    for entry in maps.pairs::<String, LuaTable>() {
        let (owner, table) = entry?;
        for entry in table.pairs::<String, LuaTable>() {
            let (_, row) = entry?;
            let buf: Option<u64> = row.get("buf_id")?;
            let kind: Option<String> = row.get("kind")?;
            let mode: String = row.get("mode")?;
            if kind != opts.kind
                || (buf.is_some() && buf != opts.buf.map(DocumentId::get))
                || wanted.is_some_and(|wanted| wanted != mode)
            {
                continue;
            }
            let rank = (buf.is_some(), owner == "user", row.get("order")?);
            let key = (row.get("keys")?, mode);
            if rows.get(&key).is_some_and(|(old, _)| *old >= rank) {
                continue;
            }
            let copy = lua.create_table()?;
            for field in [
                "mode", "keys", "rhs", "desc", "owner", "kind", "expr", "nowait",
            ] {
                copy.set(field, row.get::<LuaValue>(field)?)?;
            }
            if let Some(buf) = buf {
                copy.set("buf", buf_value(lua, buf)?)?;
            }
            rows.insert(key, (rank, copy));
        }
    }
    lua.create_sequence_from(rows.into_values().map(|(_, row)| row))
}

fn action_with_args(id: String, args: Option<&LuaTable>) -> LuaResult<String> {
    let mut full = id;
    if let Some(args) = args {
        for arg in args.sequence_values::<LuaValue>() {
            full.push(':');
            match arg? {
                LuaValue::String(text) => full.push_str(&text.to_str()?),
                LuaValue::Integer(number) => full.push_str(&number.to_string()),
                LuaValue::Number(number) => full.push_str(&number.to_string()),
                other => {
                    return Err(error(format!(
                        "action arguments must be strings or numbers, got {}",
                        other.type_name()
                    )))
                }
            }
        }
    }
    Ok(full)
}

fn map_rhs(lua: &Lua, rhs: &LuaValue, opts: &MapOpts) -> LuaResult<Option<String>> {
    match rhs {
        LuaValue::String(_) if opts.expr => Err(error("map expr requires a function")),
        LuaValue::String(text) => {
            let action = action_with_args(text.to_str()?.to_string(), opts.args.as_ref())?;
            resolve_action(lua, "rift.map.set", &action).map(Some)
        }
        LuaValue::Function(_) if opts.args.is_some() => Err(error("map args require an action id")),
        LuaValue::Function(_) => Ok(None),
        other => Err(error(format!(
            "map rhs must be an action id or a function, got {}",
            other.type_name()
        ))),
    }
}

fn map_set(
    lua: &Lua,
    shared: &RefCell<LuaSharedState>,
    next_id: &Cell<u64>,
    (modes, keys, rhs, opts): (LuaValue, String, LuaValue, Option<LuaTable>),
) -> LuaResult<()> {
    let modes = validated_modes(modes)?;
    let keys = normalized_keys(&keys)?;
    let opts = MapOpts::parse(lua, shared, opts, true)?;
    let action = map_rhs(lua, &rhs, &opts)?;
    let plugin = current_plugin(shared);
    let owner = plugin.as_deref().unwrap_or("user");
    let rows = owner_maps(lua, owner)?;
    let modes = modes.iter().filter_map(|mode| mode_short(mode));
    let modes = modes.take(if opts.kind.is_some() { 1 } else { usize::MAX });
    for mode in modes {
        let slot = opts.slot(mode, &keys);
        delete_map_row(lua, &rows, &slot)?;
        let order = next_id.get();
        next_id.set(order + 1);
        let row = lua.create_table()?;
        row.set("mode", mode)?;
        row.set("keys", keys.as_str())?;
        row.set("rhs", action.as_deref().unwrap_or("function"))?;
        row.set("owner", owner)?;
        row.set("kind", opts.kind.as_deref())?;
        row.set("desc", opts.desc.as_deref())?;
        row.set("buf_id", opts.buf.map(DocumentId::get))?;
        row.set("nowait", opts.nowait)?;
        row.set("expr", opts.expr)?;
        row.set("order", order)?;
        let action = if let LuaValue::Function(callback) = &rhs {
            let id = format!("mapfn#{order}");
            let entry = lua.create_table()?;
            entry.set("fn", callback)?;
            entry.set("plugin", plugin.as_deref())?;
            entry.set("keys", keys.as_str())?;
            entry.set("expr", opts.expr)?;
            let actions: LuaTable = lua.globals().get("_rift_actions")?;
            actions.set(id.as_str(), entry)?;
            row.set("anonymous", id.as_str())?;
            format!("plugin:{id}")
        } else {
            action.clone().expect("validated action")
        };
        rows.set(slot, row)?;
        let mutation = if let Some(kind) = &opts.kind {
            PluginMutation::MapKeyKind {
                kind: kind.clone(),
                keys: keys.clone(),
                action,
                nowait: opts.nowait,
            }
        } else {
            PluginMutation::MapKey {
                mode: mode.to_owned(),
                keys: keys.clone(),
                action,
                buf: opts.buf,
                nowait: opts.nowait,
            }
        };
        shared.borrow_mut().mutations.push(mutation);
    }
    Ok(())
}

fn map_del(
    lua: &Lua,
    shared: &RefCell<LuaSharedState>,
    (modes, keys, opts): (LuaValue, String, Option<LuaTable>),
) -> LuaResult<()> {
    let modes = validated_modes(modes)?;
    let keys = normalized_keys(&keys)?;
    let opts = MapOpts::parse(lua, shared, opts, false)?;
    let plugin = current_plugin(shared);
    let rows = owner_maps(lua, plugin.as_deref().unwrap_or("user"))?;
    let slots: Vec<_> = modes
        .iter()
        .filter_map(|mode| mode_short(mode))
        .take(if opts.kind.is_some() { 1 } else { usize::MAX })
        .map(|mode| opts.slot(mode, &keys))
        .collect();
    if plugin.is_some() {
        for slot in &slots {
            if !rows.contains_key(slot.as_str())? {
                return Err(error(format!("no mapping of yours for {keys}")));
            }
        }
    }
    for slot in slots {
        if let Some(row) = delete_map_row(lua, &rows, &slot)? {
            unmap_row(shared, &row)?;
        }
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
    let full = action_with_args(id, args.as_ref())?;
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
    let sh = Rc::clone(shared);
    map.set(
        "list",
        lua.create_function(
            move |lua, (mode, opts): (Option<String>, Option<LuaTable>)| {
                map_list(lua, &sh, mode.as_deref(), opts)
            },
        )?,
    )?;
    let sh = Rc::clone(shared);
    lua.globals().set(
        "_rift_unload_maps",
        lua.create_function(move |lua, owner: String| {
            let maps: LuaTable = lua.globals().get("_rift_plugin_keymaps")?;
            if let Some(rows) = maps.get::<Option<LuaTable>>(owner.as_str())? {
                remove_rows(lua, &rows, None, |row| unmap_row(&sh, row))?;
                maps.set(owner, LuaNil)?;
            }
            Ok(())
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
