use super::{parse_style, LuaHost, LuaSharedState};
use crate::layer::CellStyle;
use crate::plugin::lua_value::{interned, lua_int};
use crate::plugin::PluginMutation;
use crate::status::{PluginStatusItem, PluginStatusPlace};
use mlua::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

type Shared = Rc<RefCell<LuaSharedState>>;

const STATUS_QUOTA: usize = 8;
const REGISTRY_KEY: &str = "rift.status_handles";
const OPTIONS: [&str; 5] = ["id", "place", "priority", "render", "style"];

struct Item {
    serial: u64,
    id: String,
    plugin: Option<Rc<str>>,
    place: PluginStatusPlace,
    priority: i64,
    style: CellStyle,
    render: LuaFunction,
    text: String,
    dirty: bool,
}

#[derive(Clone, PartialEq, Eq)]
struct Context {
    buf: u64,
    win: u64,
    mode: String,
    cursor: usize,
    len: usize,
    lines: usize,
    modified: bool,
    cols: u16,
}

#[derive(Default)]
pub(super) struct StatusItems {
    next_serial: u64,
    items: Vec<Item>,
    context: Option<Context>,
    changed: bool,
}

type Due = (u64, LuaFunction, Option<Rc<str>>);

impl StatusItems {
    pub(super) fn remove_owned(&mut self, plugin: &str) {
        let before = self.items.len();
        self.items
            .retain(|item| item.plugin.as_deref() != Some(plugin));
        self.changed |= self.items.len() != before;
    }

    fn wants_render(&self) -> bool {
        self.changed || !self.items.is_empty()
    }

    fn owned_count(&self, plugin: Option<&str>, except: &str) -> usize {
        self.items
            .iter()
            .filter(|item| item.plugin.as_deref() == plugin && item.id != except)
            .count()
    }

    fn insert(&mut self, mut item: Item) -> u64 {
        self.next_serial += 1;
        item.serial = self.next_serial;
        self.items
            .retain(|other| other.plugin != item.plugin || other.id != item.id);
        let serial = item.serial;
        self.items.push(item);
        self.changed = true;
        serial
    }

    fn remove(&mut self, serial: u64) -> bool {
        let before = self.items.len();
        self.items.retain(|item| item.serial != serial);
        let removed = self.items.len() != before;
        self.changed |= removed;
        removed
    }

    fn refresh(&mut self, serial: u64) -> bool {
        self.items
            .iter_mut()
            .find(|item| item.serial == serial)
            .map(|item| item.dirty = true)
            .is_some()
    }

    fn contains(&self, serial: u64) -> bool {
        self.items.iter().any(|item| item.serial == serial)
    }

    fn begin(&mut self, context: Context) -> Vec<Due> {
        if self.context.as_ref() != Some(&context) {
            self.context = Some(context);
            for item in &mut self.items {
                item.dirty = true;
            }
        }
        self.items
            .iter()
            .filter(|item| item.dirty)
            .map(|item| (item.serial, item.render.clone(), item.plugin.clone()))
            .collect()
    }

    fn set_text(&mut self, serial: u64, text: String) {
        if let Some(item) = self.items.iter_mut().find(|item| item.serial == serial) {
            item.dirty = false;
            if item.text != text {
                item.text = text;
                self.changed = true;
            }
        }
    }
}

fn error(message: impl Into<String>) -> LuaError {
    LuaError::RuntimeError(message.into())
}

fn context_of(state: &LuaSharedState) -> Context {
    let buf = u64::try_from(state.buf_id).unwrap_or(u64::MAX);
    let snapshot = state.bufs.get(&buf);
    Context {
        buf,
        win: state.focused_win_id,
        mode: state.mode.clone(),
        cursor: snapshot.map_or(0, |snap| snap.buffer.cursor()),
        len: snapshot.map_or(0, |snap| snap.buffer.len()),
        lines: snapshot.map_or(0, |snap| snap.buffer.get_total_lines()),
        modified: snapshot.is_some_and(|snap| snap.meta.is_dirty),
        cols: state.window_size.1,
    }
}

fn context_table(lua: &Lua, state: &LuaSharedState) -> LuaResult<LuaTable> {
    let context = context_of(state);
    let table = lua.create_table()?;
    table.set("buf", super::handles_api::buf_value(lua, context.buf)?)?;
    table.set("win", super::windows_api::win_value(lua, context.win)?)?;
    table.set("mode", context.mode)?;
    table.set("modified", context.modified)?;
    table.set("cols", context.cols)?;
    if let Some(snap) = state.bufs.get(&context.buf) {
        let (row, col) = snap.buffer.char_to_row_byte_col(context.cursor);
        let cursor = lua.create_table()?;
        cursor.set("row", lua_int(row + 1))?;
        cursor.set("col", lua_int(col))?;
        table.set("cursor", cursor)?;
        table.set("filetype", snap.meta.filetype.clone())?;
        table.set("path", snap.meta.file_path.clone())?;
    }
    Ok(table)
}

fn render_text(value: LuaValue) -> LuaResult<String> {
    let text = match value {
        LuaValue::Nil | LuaValue::Boolean(false) => String::new(),
        LuaValue::String(text) => text.to_str()?.to_string(),
        LuaValue::Integer(number) => number.to_string(),
        LuaValue::Number(number) => number.to_string(),
        other => {
            return Err(error(format!(
                "render must return a string, got {}",
                other.type_name()
            )))
        }
    };
    Ok(text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect())
}

struct StatusHandle {
    serial: u64,
    id: String,
}

impl mlua::UserData for StatusHandle {
    fn add_fields<F: mlua::UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("id", |_, this| Ok(this.id.clone()));
    }

    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("remove", |lua, this, ()| {
            let shared = shared_state(lua)?;
            let removed = shared.borrow_mut().status.remove(this.serial);
            if removed {
                shared
                    .borrow_mut()
                    .mutations
                    .push(PluginMutation::UiStatusRefresh);
            }
            Ok(removed)
        });
        methods.add_method("refresh", |lua, this, ()| {
            let shared = shared_state(lua)?;
            let found = shared.borrow_mut().status.refresh(this.serial);
            if found {
                shared
                    .borrow_mut()
                    .mutations
                    .push(PluginMutation::UiStatusRefresh);
            }
            Ok(())
        });
        methods.add_method("is_valid", |lua, this, ()| {
            Ok(shared_state(lua)?.borrow().status.contains(this.serial))
        });
        methods.add_meta_method(LuaMetaMethod::ToString, |_, this, ()| {
            Ok(format!("status:{}", this.id))
        });
    }
}

fn shared_state(lua: &Lua) -> LuaResult<Shared> {
    lua.app_data_ref::<Shared>()
        .map(|shared| Rc::clone(&shared))
        .ok_or_else(|| error("plugin state unavailable"))
}

fn parse_place(value: Option<&str>) -> LuaResult<PluginStatusPlace> {
    match value {
        None | Some("left") => Ok(PluginStatusPlace::Left),
        Some("right") => Ok(PluginStatusPlace::Right),
        Some("winbar") => Err(error(
            "rift.ui.status place \"winbar\" is not supported yet: there is no winbar",
        )),
        Some(other) => Err(error(format!(
            "rift.ui.status: unknown place \"{other}\"; expected left or right"
        ))),
    }
}

fn create(lua: &Lua, shared: &Shared, opts: &LuaTable) -> LuaResult<LuaAnyUserData> {
    for pair in opts.pairs::<LuaValue, LuaValue>() {
        let LuaValue::String(name) = pair?.0 else {
            return Err(error("rift.ui.status: options must have string keys"));
        };
        let name = name.to_str()?;
        if !OPTIONS.contains(&&*name) {
            return Err(error(format!("rift.ui.status: unknown option \"{name}\"")));
        }
    }
    let id = match opts.get::<LuaValue>("id")? {
        LuaValue::String(id) if !id.as_bytes().is_empty() => id.to_str()?.to_string(),
        _ => return Err(error("rift.ui.status: id must be a non-empty string")),
    };
    let place = parse_place(opts.get::<Option<String>>("place")?.as_deref())?;
    let priority = opts.get::<Option<i64>>("priority")?.unwrap_or(0);
    let LuaValue::Function(render) = opts.get::<LuaValue>("render")? else {
        return Err(error("rift.ui.status: render must be a function"));
    };
    let style = match opts.get::<LuaValue>("style")? {
        LuaValue::Nil => CellStyle::default(),
        LuaValue::Table(style) => {
            let style = parse_style(&style)?;
            CellStyle {
                fg: style.fg,
                bg: style.bg,
                attrs: style.attrs,
            }
        }
        _ => return Err(error("rift.ui.status: style must be a table")),
    };
    let mut state = shared.borrow_mut();
    if !state.is_active {
        return Err(error("rift.ui.status: plugin generation is retired"));
    }
    let plugin: Option<Rc<str>> = state.current_plugin.as_deref().map(Rc::from);
    if state.status.owned_count(plugin.as_deref(), &id) >= STATUS_QUOTA {
        return Err(error(format!(
            "rift.ui.status: item quota exceeded ({STATUS_QUOTA} per plugin)"
        )));
    }
    let serial = state.status.insert(Item {
        serial: 0,
        id: id.clone(),
        plugin,
        place,
        priority,
        style,
        render,
        text: String::new(),
        dirty: true,
    });
    state.mutations.push(PluginMutation::UiStatusRefresh);
    drop(state);
    interned(lua, REGISTRY_KEY, serial, || StatusHandle { serial, id })
}

pub(super) fn register(lua: &Lua, ui: &LuaTable, shared: &Shared) -> LuaResult<()> {
    let sh = Rc::clone(shared);
    ui.set(
        "status",
        lua.create_function(move |lua, opts: LuaTable| create(lua, &sh, &opts))?,
    )
}

impl LuaHost {
    pub(in crate::plugin) fn status_wanted(&self) -> bool {
        self.shared.borrow().status.wants_render()
    }

    pub(in crate::plugin) fn render_status(&self) -> Option<Vec<PluginStatusItem>> {
        let due = {
            let mut guard = self.shared.borrow_mut();
            let state = &mut *guard;
            if !state.status.wants_render() {
                return None;
            }
            let context = context_of(state);
            state.status.begin(context)
        };
        for (serial, render, plugin) in due {
            let plugin = plugin.as_deref();
            if self.is_disabled(plugin) {
                continue;
            }
            let outcome = self.call_plugin(plugin, Self::AUTO_DISPATCH_BUDGET, || {
                let context = context_table(&self.lua, &self.shared.borrow())?;
                render_text(render.call::<LuaValue>(context)?)
            });
            match outcome {
                Ok(text) => self.shared.borrow_mut().status.set_text(serial, text),
                Err(failure) => {
                    self.shared.borrow_mut().status.remove(serial);
                    self.report_error(
                        plugin,
                        "rift.ui.status",
                        &format!("item removed after render failure: {failure}"),
                    );
                }
            }
        }
        let mut guard = self.shared.borrow_mut();
        let state = &mut *guard;
        if !std::mem::take(&mut state.status.changed) {
            return None;
        }
        let mut items: Vec<&Item> = state
            .status
            .items
            .iter()
            .filter(|item| !item.text.is_empty() && !state.plugin_disabled(item.plugin.as_deref()))
            .collect();
        items.sort_by_key(|item| std::cmp::Reverse(item.priority));
        Some(
            items
                .into_iter()
                .map(|item| PluginStatusItem {
                    place: item.place,
                    text: item.text.clone(),
                    style: item.style,
                })
                .collect(),
        )
    }
}
