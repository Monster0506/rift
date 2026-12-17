use super::{LuaHost, LuaSharedState};
use crate::plugin::ui::{ConfirmChoice, PromptOutcome, PromptSpec};
use crate::plugin::{PluginGeneration, PluginMutation};
use mlua::prelude::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

type Shared = Rc<RefCell<LuaSharedState>>;

const PENDING_QUOTA: usize = 8;
const MAX_CHOICES: usize = 20;
static NEXT_PENDING_ID: AtomicU64 = AtomicU64::new(1);

enum Completer {
    Words(Vec<String>),
    Function(LuaFunction),
}

enum Kind {
    Input { complete: Option<Completer> },
    Select { items: LuaTable },
    Confirm,
    Key,
}

struct Pending {
    callback: LuaFunction,
    plugin: Option<Rc<str>>,
    kind: Kind,
}

#[derive(Default)]
pub(super) struct PendingUi {
    entries: HashMap<u64, Pending>,
}

impl PendingUi {
    pub(super) fn remove_owned(&mut self, plugin: &str) {
        self.entries
            .retain(|_, pending| pending.plugin.as_deref() != Some(plugin));
    }

    fn owned_count(&self, plugin: Option<&str>) -> usize {
        self.entries
            .values()
            .filter(|pending| pending.plugin.as_deref() == plugin)
            .count()
    }
}

fn error(message: impl Into<String>) -> LuaError {
    LuaError::RuntimeError(message.into())
}

pub(super) fn reject_unknown(opts: &LuaTable, what: &str, allowed: &[&str]) -> LuaResult<()> {
    for pair in opts.pairs::<LuaValue, LuaValue>() {
        let (key, _) = pair?;
        let LuaValue::String(name) = key else {
            return Err(error(format!("{what}: options must have string keys")));
        };
        let name = name.to_str()?;
        if !allowed.contains(&&*name) {
            return Err(error(format!("{what}: unknown option \"{name}\"")));
        }
    }
    Ok(())
}

fn opt_string(opts: &LuaTable, what: &str, key: &str) -> LuaResult<Option<String>> {
    match opts.get::<LuaValue>(key)? {
        LuaValue::Nil => Ok(None),
        LuaValue::String(text) => Ok(Some(text.to_str()?.to_string())),
        _ => Err(error(format!("{what}: {key} must be a string"))),
    }
}

fn enqueue(
    shared: &Shared,
    callback: LuaFunction,
    kind: Kind,
    what: &str,
    mutation: impl FnOnce(u64, Option<String>) -> PluginMutation,
) -> LuaResult<u64> {
    let mut state = shared.borrow_mut();
    if !state.is_active {
        return Err(error(format!("{what}: plugin generation is retired")));
    }
    let owner = state.current_plugin.clone();
    if state.ui.owned_count(owner.as_deref()) >= PENDING_QUOTA {
        return Err(error(format!(
            "{what}: pending UI request quota exceeded ({PENDING_QUOTA} per plugin)"
        )));
    }
    let id = NEXT_PENDING_ID.fetch_add(1, Ordering::Relaxed);
    state.ui.entries.insert(
        id,
        Pending {
            callback,
            plugin: owner.as_deref().map(Rc::from),
            kind,
        },
    );
    state.mutations.push(mutation(id, owner));
    Ok(id)
}

pub(super) struct KeyCapture {
    id: u64,
}

fn shared_state(lua: &Lua) -> LuaResult<Shared> {
    lua.app_data_ref::<Shared>()
        .map(|shared| Rc::clone(&shared))
        .ok_or_else(|| error("plugin state unavailable"))
}

impl mlua::UserData for KeyCapture {
    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("cancel", |lua, this, ()| {
            let shared = shared_state(lua)?;
            let mut state = shared.borrow_mut();
            let pending = state.ui.entries.remove(&this.id).is_some();
            if pending {
                state
                    .mutations
                    .push(PluginMutation::UiCancelKey { id: this.id });
            }
            Ok(pending)
        });
        methods.add_method("is_valid", |lua, this, ()| {
            Ok(shared_state(lua)?
                .borrow()
                .ui
                .entries
                .contains_key(&this.id))
        });
        methods.add_meta_method(LuaMetaMethod::ToString, |_, this, ()| {
            Ok(format!("keycapture:{}", this.id))
        });
    }
}

fn input(shared: &Shared, opts: &LuaTable, callback: LuaFunction) -> LuaResult<()> {
    const WHAT: &str = "rift.ui.input";
    reject_unknown(opts, WHAT, &["prompt", "default", "complete"])?;
    let prompt = opt_string(opts, WHAT, "prompt")?.unwrap_or_default();
    let default = opt_string(opts, WHAT, "default")?.unwrap_or_default();
    let complete = match opts.get::<LuaValue>("complete")? {
        LuaValue::Nil => None,
        LuaValue::Function(function) => Some(Completer::Function(function)),
        LuaValue::Table(words) => Some(Completer::Words(
            words
                .sequence_values::<String>()
                .collect::<LuaResult<Vec<_>>>()?,
        )),
        _ => {
            return Err(error(format!(
                "{WHAT}: complete must be a list of strings or a function"
            )))
        }
    };
    enqueue(
        shared,
        callback,
        Kind::Input { complete },
        WHAT,
        |id, owner| PluginMutation::UiPrompt {
            id,
            owner,
            spec: PromptSpec::Input { prompt, default },
        },
    )
    .map(|_| ())
}

fn label_of(what: &str, index: usize, value: &LuaValue) -> LuaResult<String> {
    match value {
        LuaValue::String(text) => Ok(text.to_str()?.to_string()),
        LuaValue::Integer(number) => Ok(number.to_string()),
        LuaValue::Number(number) => Ok(number.to_string()),
        other => Err(error(format!(
            "{what}: item {index} is a {}; return a string from opts.format",
            other.type_name()
        ))),
    }
}

fn select(
    lua: &Lua,
    shared: &Shared,
    items: &LuaTable,
    opts: Option<&LuaTable>,
    callback: LuaFunction,
) -> LuaResult<()> {
    const WHAT: &str = "rift.ui.select";
    let mut prompt = String::new();
    let mut format = None;
    if let Some(opts) = opts {
        reject_unknown(opts, WHAT, &["prompt", "format"])?;
        prompt = opt_string(opts, WHAT, "prompt")?.unwrap_or_default();
        format = match opts.get::<LuaValue>("format")? {
            LuaValue::Nil => None,
            LuaValue::Function(function) => Some(function),
            _ => return Err(error(format!("{WHAT}: format must be a function"))),
        };
    }
    let len = items.raw_len();
    let stored = lua.create_table_with_capacity(len, 0)?;
    let mut labels = Vec::with_capacity(len);
    for index in 1..=len {
        let item: LuaValue = items.raw_get(index)?;
        let label = match &format {
            Some(format) => label_of(WHAT, index, &format.call::<LuaValue>(item.clone())?)?,
            None => match &item {
                LuaValue::Table(_) | LuaValue::UserData(_) => {
                    return Err(error(format!(
                        "{WHAT}: item {index} is a {}; pass opts.format to render it",
                        item.type_name()
                    )))
                }
                other => label_of(WHAT, index, other)?,
            },
        };
        stored.raw_set(index, item)?;
        labels.push(label);
    }
    enqueue(
        shared,
        callback,
        Kind::Select { items: stored },
        WHAT,
        |id, owner| PluginMutation::UiPrompt {
            id,
            owner,
            spec: PromptSpec::Select {
                prompt,
                items: labels,
            },
        },
    )
    .map(|_| ())
}

fn parse_choice(raw: &str) -> ConfirmChoice {
    let mut label = String::new();
    let mut hotkey = None;
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '&' {
            label.push(c);
            continue;
        }
        match chars.peek() {
            Some('&') => {
                chars.next();
                label.push('&');
            }
            Some(&next) if hotkey.is_none() => hotkey = next.to_lowercase().next(),
            _ => {}
        }
    }
    let hotkey = hotkey.or_else(|| {
        label
            .chars()
            .find(|c| c.is_alphanumeric())
            .and_then(|c| c.to_lowercase().next())
    });
    ConfirmChoice { label, hotkey }
}

fn parse_choices(value: LuaValue) -> LuaResult<Vec<ConfirmChoice>> {
    const WHAT: &str = "rift.ui.confirm";
    let raw: Vec<String> = match value {
        LuaValue::Nil => vec!["&Yes".to_string(), "&No".to_string()],
        LuaValue::Table(table) => table
            .sequence_values::<String>()
            .collect::<LuaResult<Vec<_>>>()?,
        _ => return Err(error(format!("{WHAT}: choices must be a list of strings"))),
    };
    if raw.is_empty() || raw.len() > MAX_CHOICES {
        return Err(error(format!(
            "{WHAT}: choices must hold 1 to {MAX_CHOICES} entries"
        )));
    }
    let mut choices: Vec<ConfirmChoice> = raw.iter().map(|text| parse_choice(text)).collect();
    let mut seen = HashSet::new();
    for choice in &mut choices {
        if choice.hotkey.is_some_and(|key| !seen.insert(key)) {
            choice.hotkey = None;
        }
    }
    Ok(choices)
}

fn confirm(
    shared: &Shared,
    message: String,
    choices: LuaValue,
    callback: Option<LuaFunction>,
) -> LuaResult<()> {
    let (choices, callback) = match (choices, callback) {
        (LuaValue::Function(callback), None) => (LuaValue::Nil, callback),
        (choices, Some(callback)) => (choices, callback),
        _ => return Err(error("rift.ui.confirm: a callback function is required")),
    };
    let choices = parse_choices(choices)?;
    enqueue(
        shared,
        callback,
        Kind::Confirm,
        "rift.ui.confirm",
        |id, owner| PluginMutation::UiPrompt {
            id,
            owner,
            spec: PromptSpec::Confirm { message, choices },
        },
    )
    .map(|_| ())
}

pub(super) fn register(lua: &Lua, api: &LuaTable, ui: &LuaTable, shared: &Shared) -> LuaResult<()> {
    let sh = Rc::clone(shared);
    ui.set(
        "input",
        lua.create_function(move |_, (opts, callback): (LuaTable, LuaFunction)| {
            input(&sh, &opts, callback)
        })?,
    )?;
    let sh = Rc::clone(shared);
    ui.set(
        "select",
        lua.create_function(
            move |lua, (items, opts, callback): (LuaTable, Option<LuaTable>, LuaFunction)| {
                select(lua, &sh, &items, opts.as_ref(), callback)
            },
        )?,
    )?;
    let sh = Rc::clone(shared);
    ui.set(
        "confirm",
        lua.create_function(
            move |_, (message, choices, callback): (String, LuaValue, Option<LuaFunction>)| {
                confirm(&sh, message, choices, callback)
            },
        )?,
    )?;

    let input_api = lua.create_table()?;
    let sh = Rc::clone(shared);
    input_api.set(
        "getchar",
        lua.create_function(move |_, callback: LuaFunction| {
            let id = enqueue(
                &sh,
                callback,
                Kind::Key,
                "rift.input.getchar",
                |id, owner| PluginMutation::UiCaptureKey { id, owner },
            )?;
            Ok(KeyCapture { id })
        })?,
    )?;
    api.set("input", input_api)
}

impl LuaHost {
    fn take_pending(&self, id: u64, origin: Option<PluginGeneration>) -> Option<Pending> {
        let pending = self.shared.borrow_mut().ui.entries.remove(&id)?;
        let plugin = pending.plugin.as_deref();
        (Some(self.origin_of(plugin)) == origin && !self.is_disabled(plugin)).then_some(pending)
    }

    fn origin_of(&self, plugin: Option<&str>) -> PluginGeneration {
        let known = plugin.and_then(|name| self.shared.borrow().plugin_origins.get(name).copied());
        known.unwrap_or(self.generation)
    }

    pub(in crate::plugin) fn deliver_ui_prompt(
        &self,
        id: u64,
        origin: Option<PluginGeneration>,
        outcome: PromptOutcome,
    ) {
        let Some(pending) = self.take_pending(id, origin) else {
            return;
        };
        let plugin = pending.plugin.as_deref();
        let result = self.call_plugin(plugin, Self::USER_CALL_BUDGET, || {
            match (&pending.kind, outcome) {
                (Kind::Input { .. }, PromptOutcome::Text(text)) => {
                    pending.callback.call::<()>(text)
                }
                (Kind::Select { items }, PromptOutcome::Choice(index)) => pending
                    .callback
                    .call::<()>((items.raw_get::<LuaValue>(index + 1)?, index + 1)),
                (Kind::Confirm, PromptOutcome::Choice(index)) => {
                    pending.callback.call::<()>(index + 1)
                }
                (Kind::Select { .. }, _) => pending.callback.call::<()>((LuaNil, LuaNil)),
                _ => pending.callback.call::<()>(LuaNil),
            }
        });
        if let Err(error) = result {
            self.report_error(plugin, "rift.ui", &error);
        }
    }

    pub(in crate::plugin) fn deliver_ui_key(
        &self,
        id: u64,
        origin: Option<PluginGeneration>,
        key: &str,
    ) {
        let Some(pending) = self.take_pending(id, origin) else {
            return;
        };
        let plugin = pending.plugin.as_deref();
        let result = self.call_plugin(plugin, Self::USER_CALL_BUDGET, || {
            pending.callback.call::<()>((LuaNil, key))
        });
        if let Err(error) = result {
            self.report_error(plugin, "rift.input.getchar", &error);
        }
    }

    pub(in crate::plugin) fn complete_ui_input(
        &self,
        id: u64,
        origin: Option<PluginGeneration>,
        text: &str,
    ) -> Vec<String> {
        let completer = {
            let state = self.shared.borrow();
            let Some(pending) = state.ui.entries.get(&id) else {
                return Vec::new();
            };
            let plugin = pending.plugin.as_deref();
            let known = plugin.and_then(|name| state.plugin_origins.get(name).copied());
            if Some(known.unwrap_or(self.generation)) != origin {
                return Vec::new();
            }
            match &pending.kind {
                Kind::Input {
                    complete: Some(Completer::Words(words)),
                } => {
                    return words
                        .iter()
                        .filter(|word| word.starts_with(text))
                        .cloned()
                        .collect()
                }
                Kind::Input {
                    complete: Some(Completer::Function(function)),
                } => (function.clone(), pending.plugin.clone()),
                _ => return Vec::new(),
            }
        };
        let (function, plugin) = completer;
        let plugin = plugin.as_deref();
        if self.is_disabled(plugin) {
            return Vec::new();
        }
        let result = self.call_plugin(plugin, Self::AUTO_DISPATCH_BUDGET, || {
            match function.call::<LuaValue>(text)? {
                LuaValue::Nil => Ok(Vec::new()),
                LuaValue::Table(words) => words.sequence_values::<String>().collect(),
                other => Err(error(format!(
                    "complete must return a list of strings, got {}",
                    other.type_name()
                ))),
            }
        });
        result.unwrap_or_else(|error| {
            self.report_error(plugin, "rift.ui.input", &error);
            Vec::new()
        })
    }
}
