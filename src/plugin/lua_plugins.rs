use super::{events_api, plugin_options_api, run_as, run_budgeted, LuaHost, LuaSharedState};
use crate::plugin::PluginGeneration;
use mlua::prelude::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

type Shared = Rc<RefCell<LuaSharedState>>;

pub(in crate::plugin) const API_LEVEL: i64 = 1;
const PLUGINS_LAZY: bool = true;

#[derive(Clone)]
pub(in crate::plugin) struct PluginSource {
    path: PathBuf,
    dir: Option<PathBuf>,
}

impl PluginSource {
    #[cfg(test)]
    pub(in crate::plugin) fn file(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            dir: None,
        }
    }

    pub(in crate::plugin) fn identity(&self) -> String {
        match &self.dir {
            Some(dir) => dir.file_name().map_or_else(
                || dir.to_string_lossy().into_owned(),
                |name| name.to_string_lossy().into_owned(),
            ),
            None => super::plugin_identity(&self.path),
        }
    }

    pub(in crate::plugin) fn path(&self) -> &Path {
        &self.path
    }

    fn home(&self) -> PathBuf {
        self.dir
            .clone()
            .or_else(|| self.path.parent().map(Path::to_path_buf))
            .unwrap_or_default()
    }

    fn sort_key(&self) -> &Path {
        self.dir.as_deref().unwrap_or(&self.path)
    }
}

pub(in crate::plugin) fn discover(dir: &Path) -> Vec<PluginSource> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut sources: Vec<PluginSource> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter_map(|path| {
            if path.is_file() && path.extension().is_some_and(|ext| ext == "lua") {
                Some(PluginSource { path, dir: None })
            } else if path.is_dir() && path.join("init.lua").is_file() {
                Some(PluginSource {
                    path: path.join("init.lua"),
                    dir: Some(path),
                })
            } else {
                None
            }
        })
        .collect();
    sources.sort_by(|a, b| a.sort_key().cmp(b.sort_key()));
    sources
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Collected,
    Ready,
    Failed,
}

struct Spec {
    deps: Vec<String>,
    lazy: bool,
    setup: Option<LuaFunction>,
    options: Option<LuaTable>,
    actions: Option<LuaTable>,
    events: Option<LuaTable>,
    filetypes: Vec<String>,
}

struct ParsedSpec {
    name: Option<String>,
    api_level: Option<i64>,
    version: Option<String>,
    spec: Spec,
}

struct Record {
    name: String,
    alias: String,
    source: PluginSource,
    require: LuaFunction,
    search: Rc<RefCell<Vec<String>>>,
    exports: LuaValue,
    spec: Option<Spec>,
    version: Option<String>,
    status: Status,
    error: Option<String>,
    set_up: bool,
}

#[derive(Default)]
pub(super) struct Plugins {
    records: Vec<Record>,
    configured: Vec<String>,
}

impl Plugins {
    fn find(&self, name: &str) -> Option<&Record> {
        self.records.iter().find(|record| record.name == name)
    }

    fn find_mut(&mut self, name: &str) -> Option<&mut Record> {
        self.records.iter_mut().find(|record| record.name == name)
    }

    fn in_use(&self, name: &str) -> Option<&Record> {
        self.records
            .iter()
            .find(|record| record.name == name || record.alias == name)
    }
}

fn error(message: impl Into<String>) -> LuaError {
    LuaError::RuntimeError(message.into())
}

fn failure(source: &PluginSource, message: impl std::fmt::Display) -> String {
    format!("lua: {}: {message}", source.path.display())
}

fn path_text(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

pub(super) fn plugin_environment(lua: &Lua, label: &str) -> LuaResult<LuaTable> {
    let env = lua.create_table()?;
    env.set("_rift_current_plugin_file", label)?;
    let meta = lua.create_table()?;
    meta.set("__index", lua.globals())?;
    env.set_metatable(Some(meta))?;
    Ok(env)
}

pub(super) fn exec_chunk(lua: &Lua, src: &str, name: &str, env: LuaTable) -> LuaResult<LuaValue> {
    let globals = lua.globals();
    let previous: LuaValue = globals.get("_rift_current_plugin_file")?;
    globals.set("_rift_current_plugin_file", name)?;
    let result = lua
        .load(src)
        .set_name(name)
        .set_environment(env)
        .into_function()
        .and_then(|chunk| chunk.call::<LuaValue>(()));
    globals.set("_rift_current_plugin_file", previous)?;
    result
}

fn make_require(
    lua: &Lua,
    env: LuaTable,
    root: Option<PathBuf>,
    search: Rc<RefCell<Vec<String>>>,
) -> LuaResult<LuaFunction> {
    let cache = lua.create_table()?;
    lua.create_function(move |lua, module: String| {
        let cached = cache.get::<LuaValue>(module.as_str())?;
        if !cached.is_nil() {
            return Ok(cached);
        }
        let package: LuaTable = lua.globals().get("package")?;
        let loaded: LuaTable = package.get("loaded")?;
        let builtin = loaded.get::<LuaValue>(module.as_str())?;
        if !builtin.is_nil() {
            return Ok(builtin);
        }
        let relative = module.replace('.', "/");
        let mut dirs: Vec<String> = root.iter().map(|root| path_text(root)).collect();
        dirs.extend(search.borrow().iter().cloned());
        let mut candidates: Vec<String> = dirs
            .iter()
            .flat_map(|dir| {
                [
                    format!("{dir}/{relative}.lua"),
                    format!("{dir}/{relative}/init.lua"),
                ]
            })
            .collect();
        let template: String = package.get("path")?;
        candidates.extend(
            template
                .split(';')
                .map(|entry| entry.replace('?', &relative)),
        );
        let Some(found) = candidates.iter().find(|path| Path::new(path).is_file()) else {
            let tried: Vec<String> = candidates
                .iter()
                .map(|path| format!("\n\tno file '{path}'"))
                .collect();
            return Err(error(format!(
                "module '{module}' not found:{}",
                tried.concat()
            )));
        };
        let src = std::fs::read_to_string(found)
            .map_err(|e| error(format!("cannot read module '{module}' from {found}: {e}")))?;
        let chunk = lua
            .load(src.as_str())
            .set_name(found.as_str())
            .set_environment(env.clone())
            .into_function()?;
        let value = chunk.call::<LuaValue>((module.as_str(), found.as_str()))?;
        let value = if value.is_nil() {
            LuaValue::Boolean(true)
        } else {
            value
        };
        cache.set(module.as_str(), value.clone())?;
        Ok(value)
    })
}

fn claim(shared: &Shared, name: &str, source: &PluginSource) -> Result<(), String> {
    if name == "user" {
        return Err(failure(source, "plugin name 'user' is reserved"));
    }
    match shared.borrow().plugins.in_use(name) {
        Some(first) => Err(failure(
            source,
            format!(
                "plugin '{name}' is already loaded from {}",
                first.source.path.display()
            ),
        )),
        None => Ok(()),
    }
}

fn spec_field<T: FromLua>(table: &LuaTable, key: &str) -> LuaResult<Option<T>> {
    table
        .get::<Option<T>>(key)
        .map_err(|e| error(format!("field \"{key}\": {e}")))
}

fn declares_trigger(actions: Option<&LuaTable>) -> LuaResult<bool> {
    let Some(actions) = actions else {
        return Ok(false);
    };
    for entry in actions.sequence_values::<LuaTable>() {
        let entry = entry?;
        let keys = entry.get::<Option<LuaTable>>("keys")?;
        if keys.is_some_and(|keys| keys.raw_len() > 0)
            || entry.get::<Option<LuaTable>>("command")?.is_some()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn parse_spec(table: &LuaTable) -> LuaResult<ParsedSpec> {
    let name: Option<String> = spec_field(table, "name")?;
    if name
        .as_deref()
        .is_some_and(|name| name.is_empty() || name.contains(char::is_whitespace))
    {
        return Err(error("field \"name\" must be a non-empty word"));
    }
    let options: Option<LuaTable> = spec_field(table, "options")?;
    let actions: Option<LuaTable> = spec_field(table, "actions")?;
    let events: Option<LuaTable> = spec_field(table, "events")?;
    let filetypes: Vec<String> = spec_field(table, "filetypes")?.unwrap_or_default();
    let has_trigger = declares_trigger(actions.as_ref())?
        || events
            .as_ref()
            .is_some_and(|events| events.pairs::<LuaValue, LuaValue>().next().is_some())
        || !filetypes.is_empty();
    let lazy = spec_field::<bool>(table, "lazy")?.unwrap_or(has_trigger);
    if lazy && !has_trigger {
        return Err(error(
            "plugin is lazy but declares no trigger (actions.keys, actions.command, events or filetypes)",
        ));
    }
    Ok(ParsedSpec {
        name,
        api_level: spec_field(table, "api_level")?,
        version: spec_field(table, "version")?,
        spec: Spec {
            deps: spec_field(table, "deps")?.unwrap_or_default(),
            lazy,
            setup: spec_field(table, "setup")?,
            options,
            actions,
            events,
            filetypes,
        },
    })
}

fn unload_registrations(lua: &Lua, names: &[&str]) -> LuaResult<()> {
    let unload: LuaFunction = lua.globals().get("_rift_plugin_unload")?;
    for name in names {
        unload.call::<()>(*name)?;
    }
    Ok(())
}

fn fail(lua: &Lua, shared: &Shared, alias: &str, message: &str, unload: bool) {
    let name = shared
        .borrow_mut()
        .plugins
        .records
        .iter_mut()
        .find(|record| record.alias == alias)
        .map(|record| {
            record.status = Status::Failed;
            record.error = Some(message.to_owned());
            record.name.clone()
        });
    let mut names = vec![alias.to_owned()];
    names.extend(name.filter(|name| name != alias));
    if unload {
        for name in &names {
            let _ = unload_registrations(lua, &[name.as_str()]);
        }
    }
    if let Ok(errors) = lua.globals().get::<LuaTable>("_rift_load_errors") {
        for name in &names {
            let _ = errors.set(name.as_str(), message);
        }
    }
}

fn copy_shallow(lua: &Lua, table: &LuaTable, skip: Option<&str>) -> LuaResult<LuaTable> {
    let copy = lua.create_table()?;
    for pair in table.pairs::<LuaValue, LuaValue>() {
        let (key, value) = pair?;
        if let (Some(skip), LuaValue::String(text)) = (skip, &key) {
            if text.to_str()? == skip {
                continue;
            }
        }
        copy.set(key, value)?;
    }
    Ok(copy)
}

enum Replay {
    Target(LuaFunction),
    Event(&'static str),
}

fn trampoline(lua: &Lua, shared: &Shared, plugin: &str, replay: Replay) -> LuaResult<LuaFunction> {
    let sh = Rc::clone(shared);
    let plugin = plugin.to_owned();
    lua.create_function(move |lua, args: LuaMultiValue| {
        let first_slot = i64::from(sh.borrow().next_slot);
        let ran = ensure_setup(lua, &sh, &plugin)?;
        match &replay {
            Replay::Target(target) => target.call::<LuaMultiValue>(args),
            Replay::Event(event) => {
                if let (true, Some(LuaValue::Table(ev))) = (ran, args.front()) {
                    replay_event(lua, &sh, &plugin, event, ev, first_slot)?;
                }
                Ok(LuaMultiValue::new())
            }
        }
    })
}

fn replay_event(
    lua: &Lua,
    shared: &Shared,
    plugin: &str,
    event: &str,
    ev: &LuaTable,
    first_slot: i64,
) -> LuaResult<()> {
    let handlers: LuaTable = lua.globals().get("_rift_handlers")?;
    let Some(list) = handlers.get::<Option<LuaTable>>(event)? else {
        return Ok(());
    };
    for entry in events_api::ordered_entries(lua, shared, &list, ev) {
        let Ok(entry) = entry else {
            continue;
        };
        let slot: i64 = entry.get("slot").unwrap_or(0);
        if slot < first_slot || LuaHost::entry_plugin(&entry).as_deref() != Some(plugin) {
            continue;
        }
        let callback: LuaFunction = entry.get("fn")?;
        events_api::take_once(lua, &entry);
        run_as(shared, Some(plugin), || callback.call::<()>(ev.clone()))?;
    }
    Ok(())
}

fn declare_options(lua: &Lua, rift: &LuaTable, name: &str, options: &LuaTable) -> LuaResult<()> {
    let define: LuaFunction = rift.get::<LuaTable>("opt")?.get("define")?;
    for pair in options.pairs::<String, LuaTable>() {
        let (key, def) = pair?;
        let full = copy_shallow(lua, &def, None)?;
        full.set("name", format!("{name}.{key}"))?;
        define.call::<()>(full)?;
    }
    Ok(())
}

fn declare_actions(
    lua: &Lua,
    shared: &Shared,
    rift: &LuaTable,
    name: &str,
    spec: &Spec,
    actions: &LuaTable,
) -> LuaResult<()> {
    let register: LuaFunction = rift.get::<LuaTable>("action")?.get("register")?;
    for entry in actions.sequence_values::<LuaTable>() {
        let entry = copy_shallow(lua, &entry?, None)?;
        if spec.lazy {
            if let Some(run) = entry.get::<Option<LuaFunction>>("run")? {
                entry.set("run", trampoline(lua, shared, name, Replay::Target(run))?)?;
            }
        }
        register.call::<()>(entry)?;
    }
    Ok(())
}

fn declare_events(
    lua: &Lua,
    shared: &Shared,
    rift: &LuaTable,
    name: &str,
    spec: &Spec,
    events: &LuaTable,
) -> LuaResult<()> {
    let on: LuaFunction = rift.get::<LuaTable>("event")?.get("on")?;
    for pair in events.pairs::<String, LuaValue>() {
        let (event, value) = pair?;
        let (run, opts) = match value {
            LuaValue::Function(run) => (run, None),
            LuaValue::Table(table) => {
                let run = table
                    .get::<Option<LuaFunction>>("run")?
                    .ok_or_else(|| error(format!("event \"{event}\" needs a run function")))?;
                (run, Some(copy_shallow(lua, &table, Some("run"))?))
            }
            other => {
                return Err(error(format!(
                    "event \"{event}\" must be a function or a table, got {}",
                    other.type_name()
                )))
            }
        };
        let run = if spec.lazy {
            trampoline(lua, shared, name, Replay::Target(run))?
        } else {
            run
        };
        on.call::<LuaValue>((event, run, opts))?;
    }
    Ok(())
}

fn declare(lua: &Lua, shared: &Shared, name: &str, spec: &Spec) -> LuaResult<()> {
    let rift: LuaTable = lua.globals().get("rift")?;
    if let Some(options) = &spec.options {
        declare_options(lua, &rift, name, options)?;
    }
    if let Some(actions) = &spec.actions {
        declare_actions(lua, shared, &rift, name, spec, actions)?;
    }
    if let Some(events) = &spec.events {
        declare_events(lua, shared, &rift, name, spec, events)?;
    }
    if spec.lazy {
        for filetype in &spec.filetypes {
            let opts = lua.create_table()?;
            opts.set("filetype", filetype.as_str())?;
            let handler = trampoline(lua, shared, name, Replay::Event("BufOpen"))?;
            events_api::on(
                lua,
                shared,
                ("BufOpen".to_owned(), handler, Some(opts)),
                false,
            )?;
        }
    }
    Ok(())
}

fn begin(
    lua: &Lua,
    shared: &Shared,
    source: &PluginSource,
    alias: &str,
    origin: Option<PluginGeneration>,
) -> Result<(), String> {
    let label = path_text(&source.path);
    let env = plugin_environment(lua, &label).map_err(|e| failure(source, e))?;
    let search = Rc::new(RefCell::new(Vec::new()));
    let require = make_require(lua, env.clone(), source.dir.clone(), Rc::clone(&search))
        .map_err(|e| failure(source, e))?;
    env.set("require", require.clone())
        .map_err(|e| failure(source, e))?;
    {
        let mut s = shared.borrow_mut();
        if let Some(origin) = origin {
            s.plugin_origins.insert(alias.to_owned(), origin);
        }
        s.plugins.records.push(Record {
            name: alias.to_owned(),
            alias: alias.to_owned(),
            source: source.clone(),
            require,
            search,
            exports: LuaValue::Nil,
            spec: None,
            version: None,
            status: Status::Collected,
            error: None,
            set_up: false,
        });
    }
    let src = std::fs::read_to_string(&source.path)
        .map_err(|e| format!("lua: failed to read {}: {e}", source.path.display()))?;
    let value = run_as(shared, Some(alias), || {
        run_budgeted(shared, LuaHost::USER_CALL_BUDGET, || {
            exec_chunk(lua, &src, &label, env)
        })
    })
    .map_err(|e| failure(source, e))?;
    let parsed = match &value {
        LuaValue::Table(table) => Some(
            parse_spec(table).map_err(|e| failure(source, format!("invalid plugin spec: {e}")))?,
        ),
        _ => None,
    };
    let name = parsed
        .as_ref()
        .and_then(|parsed| parsed.name.clone())
        .unwrap_or_else(|| alias.to_owned());
    if name != alias {
        claim(shared, &name, source)?;
    }
    if let Some(level) = parsed.as_ref().and_then(|parsed| parsed.api_level) {
        if level > API_LEVEL {
            return Err(failure(
                source,
                format!(
                    "plugin '{name}' requires api_level {level}, but this host provides api_level {API_LEVEL}"
                ),
            ));
        }
    }
    {
        let mut s = shared.borrow_mut();
        if let Some(origin) = origin {
            s.plugin_origins.insert(name.clone(), origin);
        }
        if let Some(record) = s.plugins.records.iter_mut().find(|r| r.alias == alias) {
            record.name.clone_from(&name);
            record.exports = value;
            if let Some(parsed) = &parsed {
                record.version.clone_from(&parsed.version);
            }
        }
    }
    if let Some(parsed) = parsed {
        let declared = run_as(shared, Some(&name), || {
            run_budgeted(shared, LuaHost::USER_CALL_BUDGET, || {
                declare(lua, shared, &name, &parsed.spec)
            })
        });
        if let Err(e) = declared {
            fail(lua, shared, alias, &failure(source, &e), true);
            return Err(failure(source, e));
        }
        if let Some(record) = shared.borrow_mut().plugins.find_mut(&name) {
            record.spec = Some(parsed.spec);
        }
    }
    if let Ok(errors) = lua.globals().get::<LuaTable>("_rift_load_errors") {
        let _ = errors.set(name.as_str(), LuaNil);
        let _ = errors.set(alias, LuaNil);
    }
    Ok(())
}

pub(super) fn collect(lua: &Lua, shared: &Shared, source: &PluginSource) -> Option<String> {
    let alias = source.identity();
    let origin = shared.borrow().plugin_origins.get(&alias).copied();
    if let Err(message) = claim(shared, &alias, source) {
        return Some(message);
    }
    let Err(message) = begin(lua, shared, source, &alias, origin) else {
        return None;
    };
    let unload = shared
        .borrow()
        .plugins
        .records
        .iter()
        .any(|record| record.alias == alias && record.spec.is_none() && record.name != alias);
    fail(lua, shared, &alias, &message, unload);
    Some(message)
}

pub(super) fn ensure_setup(lua: &Lua, shared: &Shared, name: &str) -> LuaResult<bool> {
    let (deps, setup, alias) = {
        let mut guard = shared.borrow_mut();
        let Some(record) = guard.plugins.find_mut(name) else {
            return Ok(false);
        };
        if record.set_up || record.status == Status::Failed {
            return Ok(false);
        }
        record.set_up = true;
        let alias = record.alias.clone();
        let Some(spec) = &record.spec else {
            return Ok(false);
        };
        (spec.deps.clone(), spec.setup.clone(), alias)
    };
    for dep in &deps {
        ensure_setup(lua, shared, dep)?;
    }
    let opts = plugin_options_api::resolved_table(lua, shared, name)?;
    if let Some(setup) = setup {
        if let Err(e) = run_as(shared, Some(name), || setup.call::<()>(opts)) {
            let message = format!("plugin '{name}' setup failed: {e}");
            fail(lua, shared, &alias, &message, true);
            return Err(error(message));
        }
    }
    Ok(true)
}

struct Pending {
    name: String,
    alias: String,
    path: PathBuf,
    deps: Vec<String>,
}

fn find_cycle(pending: &[Pending], left: &[usize], start: usize) -> Option<Vec<String>> {
    fn walk(
        pending: &[Pending],
        left: &[usize],
        node: usize,
        start: usize,
        path: &mut Vec<usize>,
        seen: &mut HashSet<usize>,
    ) -> bool {
        for dep in &pending[node].deps {
            let Some(next) = left.iter().copied().find(|&j| pending[j].name == *dep) else {
                continue;
            };
            if next == start {
                path.push(next);
                return true;
            }
            if seen.insert(next) {
                path.push(next);
                if walk(pending, left, next, start, path, seen) {
                    return true;
                }
                path.pop();
            }
        }
        false
    }
    let mut path = vec![start];
    let mut seen = HashSet::from([start]);
    walk(pending, left, start, start, &mut path, &mut seen)
        .then(|| path.iter().map(|&i| pending[i].name.clone()).collect())
}

fn lookup(
    pending: &[Pending],
    rejected: &[Option<String>],
    known: &HashMap<String, Status>,
    name: &str,
) -> Option<Status> {
    match pending.iter().position(|p| p.name == name) {
        Some(i) if rejected[i].is_some() => Some(Status::Failed),
        Some(_) => Some(Status::Collected),
        None => known.get(name).copied(),
    }
}

fn resolve(
    pending: &[Pending],
    known: &HashMap<String, Status>,
) -> (Vec<usize>, Vec<Option<String>>) {
    let mut rejected: Vec<Option<String>> = vec![None; pending.len()];
    loop {
        let mut changed = false;
        for (i, p) in pending.iter().enumerate() {
            if rejected[i].is_some() {
                continue;
            }
            for dep in &p.deps {
                let message = match lookup(pending, &rejected, known, dep) {
                    None => Some(format!("depends on '{dep}', which is not loaded")),
                    Some(Status::Failed) => {
                        Some(format!("depends on '{dep}', which failed to load"))
                    }
                    Some(_) => None,
                };
                if message.is_some() {
                    rejected[i] = message;
                    changed = true;
                    break;
                }
            }
        }
        if !changed {
            break;
        }
    }
    let mut done: HashSet<&str> = known
        .iter()
        .filter(|(_, status)| **status == Status::Ready)
        .map(|(name, _)| name.as_str())
        .collect();
    let mut left: Vec<usize> = (0..pending.len())
        .filter(|&i| rejected[i].is_none())
        .collect();
    let mut order = Vec::new();
    while let Some(position) = left.iter().position(|&i| {
        pending[i]
            .deps
            .iter()
            .all(|dep| done.contains(dep.as_str()))
    }) {
        let i = left.remove(position);
        done.insert(pending[i].name.as_str());
        order.push(i);
    }
    for &i in &left {
        rejected[i] = Some(if let Some(path) = find_cycle(pending, &left, i) {
            format!("dependency cycle: {}", path.join(" -> "))
        } else {
            let culprit = pending[i]
                .deps
                .iter()
                .find(|dep| left.iter().any(|&j| pending[j].name == **dep))
                .map_or("a dependency", String::as_str);
            format!("depends on '{culprit}', which is part of a dependency cycle")
        });
    }
    (order, rejected)
}

fn report_unknown_config(shared: &Shared, errors: &mut Vec<String>) {
    let mut guard = shared.borrow_mut();
    let plugins = &mut guard.plugins;
    let unknown: Vec<String> = plugins
        .configured
        .iter()
        .filter(|name| plugins.in_use(name).is_none())
        .cloned()
        .collect();
    plugins.configured.retain(|name| !unknown.contains(name));
    errors.extend(
        unknown
            .into_iter()
            .map(|name| format!("rift.plugin.config: no plugin named \"{name}\"")),
    );
}

pub(super) fn finish(lua: &Lua, shared: &Shared) -> Vec<String> {
    let mut errors = Vec::new();
    let (pending, known) = {
        let s = shared.borrow();
        let pending: Vec<Pending> = s
            .plugins
            .records
            .iter()
            .filter(|record| record.status == Status::Collected)
            .map(|record| Pending {
                name: record.name.clone(),
                alias: record.alias.clone(),
                path: record.source.path.clone(),
                deps: record
                    .spec
                    .as_ref()
                    .map_or_default(|spec| spec.deps.clone()),
            })
            .collect();
        let known: HashMap<String, Status> = s
            .plugins
            .records
            .iter()
            .filter(|record| record.status != Status::Collected)
            .map(|record| (record.name.clone(), record.status))
            .collect();
        (pending, known)
    };
    let (order, rejected) = resolve(&pending, &known);
    for (p, message) in pending.iter().zip(&rejected) {
        if let Some(message) = message {
            fail(lua, shared, &p.alias, message, true);
            errors.push(format!("lua: {}: {message}", p.path.display()));
        }
    }
    for i in order {
        let p = &pending[i];
        let lazy = {
            let mut s = shared.borrow_mut();
            let Some(record) = s.plugins.find_mut(&p.name) else {
                continue;
            };
            record.status = Status::Ready;
            record.set_up |= record.spec.is_none();
            record.spec.as_ref().is_some_and(|spec| spec.lazy)
        };
        if lazy && PLUGINS_LAZY {
            continue;
        }
        let result = run_budgeted(shared, LuaHost::USER_CALL_BUDGET, || {
            ensure_setup(lua, shared, &p.name)
        });
        if let Err(e) = result {
            errors.push(format!("lua: {}: {e}", p.path.display()));
        } else {
            announce(lua, shared, "PluginLoaded", &p.name);
        }
    }
    report_unknown_config(shared, &mut errors);
    errors
}

fn announce(lua: &Lua, shared: &Shared, event: &'static str, name: &str) {
    let queue = || -> LuaResult<()> {
        let ev = lua.create_table()?;
        ev.set("name", name)?;
        let sh = Rc::clone(shared);
        let deliver =
            lua.create_function(move |lua, ()| events_api::deliver(lua, &sh, event, &ev))?;
        let rift: LuaTable = lua.globals().get("rift")?;
        rift.get::<LuaFunction>("defer")?.call::<()>(deliver)
    };
    let _ = queue();
}

fn require_user(shared: &Shared, api: &str) -> LuaResult<()> {
    match shared.borrow().current_plugin.as_deref() {
        None => Ok(()),
        Some(name) => Err(error(format!(
            "{api} is user-only (called by plugin \"{name}\")"
        ))),
    }
}

fn require_plugin(shared: &Shared, api: &str, name: &str) -> LuaResult<()> {
    if shared.borrow().plugins.find(name).is_some() {
        Ok(())
    } else {
        Err(error(format!("{api}: no plugin named \"{name}\"")))
    }
}

fn unload_plugin(lua: &Lua, shared: &Shared, name: &str) -> LuaResult<()> {
    let alias = shared
        .borrow()
        .plugins
        .find(name)
        .map(|record| record.alias.clone());
    match alias.as_deref() {
        Some(alias) if alias != name => unload_registrations(lua, &[name, alias])?,
        _ => unload_registrations(lua, &[name])?,
    }
    shared
        .borrow_mut()
        .plugins
        .records
        .retain(|record| record.name != name);
    announce(lua, shared, "PluginUnloaded", name);
    Ok(())
}

fn reload_plugin(
    lua: &Lua,
    shared: &Shared,
    name: &str,
) -> LuaResult<(Option<bool>, Option<String>)> {
    let source = {
        let s = shared.borrow();
        s.plugins
            .find(name)
            .ok_or_else(|| error(format!("rift.plugin.reload: no plugin named \"{name}\"")))?
            .source
            .clone()
    };
    unload_plugin(lua, shared, name)?;
    if let Some(message) = collect(lua, shared, &source) {
        return Ok((None, Some(message)));
    }
    let errors = finish(lua, shared);
    match errors.into_iter().next() {
        Some(message) => Ok((None, Some(message))),
        None => Ok((Some(true), None)),
    }
}

fn plugin_info(lua: &Lua, shared: &Shared, name: Option<String>) -> LuaResult<LuaTable> {
    let name = match name {
        Some(name) => name,
        None => shared.borrow().current_plugin.clone().ok_or_else(|| {
            error("rift.plugin.info: the user is not a plugin; pass a plugin name")
        })?,
    };
    let (version, lazy, ready) = {
        let s = shared.borrow();
        let record = s
            .plugins
            .find(&name)
            .ok_or_else(|| error(format!("rift.plugin.info: no plugin named \"{name}\"")))?;
        (
            record.version.clone(),
            record.spec.as_ref().is_some_and(|spec| spec.lazy),
            record.set_up,
        )
    };
    let info: LuaFunction = lua.globals().get("_rift_plugin_info")?;
    let table: LuaTable = info.call(name.as_str())?;
    table.set("version", version)?;
    table.set("lazy", lazy)?;
    table.set("ready", ready)?;
    table.set(
        "options",
        lua.create_sequence_from(plugin_options_api::owned_names(shared, &name))?,
    )?;
    let mut found: Vec<String> = shared
        .borrow()
        .bufs
        .values()
        .flat_map(|snap| snap.annotations.iter())
        .filter(|view| view.plugin.as_deref() == Some(name.as_str()))
        .filter_map(|view| view.namespace.as_deref().map(str::to_string))
        .collect();
    found.sort();
    found.dedup();
    table.set("namespaces", lua.create_sequence_from(found)?)?;
    Ok(table)
}

fn configure_plugin(lua: &Lua, shared: &Shared, name: &str, opts: &LuaTable) -> LuaResult<()> {
    require_user(shared, "rift.plugin.config")?;
    let declared = plugin_options_api::declared_keys(shared, name);
    let has_spec = shared
        .borrow()
        .plugins
        .find(name)
        .is_some_and(|record| record.spec.is_some());
    for pair in opts.pairs::<String, LuaValue>() {
        let (key, value) = pair?;
        if has_spec && !declared.contains(&key) {
            return Err(error(format!(
                "rift.plugin.config: plugin \"{name}\" has no option \"{key}\""
            )));
        }
        plugin_options_api::configure(lua, shared, &format!("{name}.{key}"), &value)?;
    }
    let mut s = shared.borrow_mut();
    if !s.plugins.configured.iter().any(|n| n == name) {
        s.plugins.configured.push(name.to_owned());
    }
    Ok(())
}

fn plugin_require(shared: &Shared, request: &str) -> LuaResult<LuaValue> {
    let (plugin, module, require, exports) = {
        let s = shared.borrow();
        let record = s
            .plugins
            .records
            .iter()
            .filter(|record| {
                request == record.name
                    || request
                        .strip_prefix(record.name.as_str())
                        .is_some_and(|rest| rest.starts_with('.'))
            })
            .max_by_key(|record| record.name.len())
            .ok_or_else(|| {
                error(format!(
                    "rift.plugin.require: no plugin provides \"{request}\""
                ))
            })?;
        let module = request
            .strip_prefix(record.name.as_str())
            .and_then(|rest| rest.strip_prefix('.'))
            .map(str::to_owned);
        (
            record.name.clone(),
            module,
            record.require.clone(),
            record.exports.clone(),
        )
    };
    match module {
        None => Ok(exports),
        Some(module) => run_as(shared, Some(&plugin), || {
            require.call::<LuaValue>(module.as_str())
        }),
    }
}

fn add_package_path(lua: &Lua, shared: &Shared, dir: &str) -> LuaResult<()> {
    let dir = dir.replace('\\', "/");
    let current = shared.borrow().current_plugin.clone();
    if let Some(search) = current.and_then(|name| {
        shared
            .borrow()
            .plugins
            .find(&name)
            .map(|record| Rc::clone(&record.search))
    }) {
        search.borrow_mut().push(dir);
        return Ok(());
    }
    let package: LuaTable = lua.globals().get("package")?;
    let path: String = package.get("path")?;
    package.set("path", format!("{path};{dir}/?.lua"))
}

pub(super) fn register(lua: &Lua, api: &LuaTable, shared: &Shared) -> LuaResult<()> {
    let plugin = lua.create_table()?;

    let sh = Rc::clone(shared);
    plugin.set(
        "current",
        lua.create_function(move |_, ()| {
            Ok(sh
                .borrow()
                .current_plugin
                .clone()
                .unwrap_or_else(|| "user".to_owned()))
        })?,
    )?;

    let sh = Rc::clone(shared);
    plugin.set(
        "dir",
        lua.create_function(move |_, ()| {
            let dir = match sh.borrow().current_plugin.as_deref() {
                Some(name) => sh
                    .borrow()
                    .plugins
                    .find(name)
                    .map_or_else(PathBuf::new, |record| record.source.home()),
                None => crate::paths::rift_dir(),
            };
            Ok(path_text(&dir))
        })?,
    )?;
    register_management(lua, &plugin, shared)?;
    register_loading(lua, &plugin, shared)?;
    api.set("plugin", plugin)
}

fn register_management(lua: &Lua, plugin: &LuaTable, shared: &Shared) -> LuaResult<()> {
    let sh = Rc::clone(shared);
    plugin.set(
        "list",
        lua.create_function(move |_, ()| {
            let mut names: Vec<String> = sh
                .borrow()
                .plugins
                .records
                .iter()
                .map(|record| record.name.clone())
                .collect();
            names.sort();
            Ok(names)
        })?,
    )?;

    let sh = Rc::clone(shared);
    plugin.set(
        "info",
        lua.create_function(move |lua, name: Option<String>| plugin_info(lua, &sh, name))?,
    )?;

    let sh = Rc::clone(shared);
    plugin.set(
        "unload",
        lua.create_function(move |lua, name: String| {
            require_user(&sh, "rift.plugin.unload")?;
            require_plugin(&sh, "rift.plugin.unload", &name)?;
            unload_plugin(lua, &sh, &name)
        })?,
    )?;

    let sh = Rc::clone(shared);
    plugin.set(
        "enable",
        lua.create_function(move |_, name: String| {
            require_user(&sh, "rift.plugin.enable")?;
            require_plugin(&sh, "rift.plugin.enable", &name)?;
            if let Some(health) = sh.borrow_mut().plugin_health.get_mut(&name) {
                health.disabled = false;
                health.budget_failures = 0;
            }
            Ok(())
        })?,
    )?;

    let sh = Rc::clone(shared);
    plugin.set(
        "disable",
        lua.create_function(move |lua, name: String| {
            require_user(&sh, "rift.plugin.disable")?;
            require_plugin(&sh, "rift.plugin.disable", &name)?;
            sh.borrow_mut()
                .plugin_health
                .entry(name.clone())
                .or_default()
                .disabled = true;
            announce(lua, &sh, "PluginDisabled", &name);
            LuaHost::clear_git_callbacks(lua, &name)?;
            LuaHost::stop_plugin_jobs(lua, &sh, &name)
        })?,
    )?;

    let sh = Rc::clone(shared);
    plugin.set(
        "reload",
        lua.create_function(move |lua, name: String| {
            require_user(&sh, "rift.plugin.reload")?;
            require_plugin(&sh, "rift.plugin.reload", &name)?;
            reload_plugin(lua, &sh, &name)
        })?,
    )?;

    Ok(())
}

fn register_loading(lua: &Lua, plugin: &LuaTable, shared: &Shared) -> LuaResult<()> {
    let sh = Rc::clone(shared);
    plugin.set(
        "config",
        lua.create_function(move |lua, (name, opts): (String, LuaTable)| {
            configure_plugin(lua, &sh, &name, &opts)
        })?,
    )?;

    let sh = Rc::clone(shared);
    plugin.set(
        "add_package_path",
        lua.create_function(move |lua, dir: String| add_package_path(lua, &sh, &dir))?,
    )?;

    let sh = Rc::clone(shared);
    plugin.set(
        "require",
        lua.create_function(move |_, name: String| plugin_require(&sh, &name))?,
    )?;
    Ok(())
}
