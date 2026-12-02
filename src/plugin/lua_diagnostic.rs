use super::annotate_api::{
    check_fields, check_namespace, error, open_for_write, queue_set, row_col, span_bytes,
};
use super::{buf_or_current, opts_buf, opts_target, parse_action, LuaSharedState};
use crate::annotations::presentation::{
    Adornment, FaceRef, Placement, Presentation, StyleOverride,
};
use crate::annotations::value::Value;
use crate::annotations::AnnotationStore;
use crate::plugin::lua_value::{lua_int, value_from_lua_table, value_into_lua};
use crate::plugin::{AnnotationAnchorSpec, AnnotationSpec, PluginMutation};
use mlua::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

type Shared = Rc<RefCell<LuaSharedState>>;

const KIND: &str = "diagnostic";
const ITEM_FIELDS: [&str; 6] = ["range", "severity", "message", "source", "code", "related"];
const QUERY_FIELDS: [&str; 3] = ["buf", "ns", "severity"];
const BUF_ONLY: [&str; 1] = ["buf"];

pub(super) fn register(lua: &Lua, api: &LuaTable, shared: &Shared) -> LuaResult<()> {
    let diagnostic = lua.create_table()?;
    let sh = Rc::clone(shared);
    diagnostic.set(
        "set",
        lua.create_function(
            move |_, (ns, list, opts): (String, LuaTable, Option<LuaTable>)| {
                set(&sh, &ns, &list, opts.as_ref())
            },
        )?,
    )?;
    let sh = Rc::clone(shared);
    diagnostic.set(
        "get",
        lua.create_function(move |lua, opts: Option<LuaTable>| get(lua, &sh, opts.as_ref()))?,
    )?;
    let sh = Rc::clone(shared);
    diagnostic.set(
        "clear",
        lua.create_function(move |_, (ns, opts): (String, Option<LuaTable>)| {
            clear(&sh, &ns, opts.as_ref())
        })?,
    )?;
    let sh = Rc::clone(shared);
    diagnostic.set(
        "count",
        lua.create_function(move |_, opts: Option<LuaTable>| count(&sh, opts.as_ref()))?,
    )?;
    for (name, action) in [
        ("next", "lsp:diagnostic:next"),
        ("prev", "lsp:diagnostic:prev"),
    ] {
        let sh = Rc::clone(shared);
        diagnostic.set(
            name,
            lua.create_function(move |_, opts: Option<LuaTable>| {
                navigate(&sh, name, action, opts.as_ref())
            })?,
        )?;
    }
    api.set("diagnostic", diagnostic)
}

fn severity(value: &LuaValue) -> LuaResult<i64> {
    match value {
        LuaValue::Integer(level @ 1..=4) => Ok(*level),
        LuaValue::String(name) => match &*name.to_str()? {
            "error" => Ok(1),
            "warning" | "warn" => Ok(2),
            "info" => Ok(3),
            "hint" => Ok(4),
            other => Err(error(format!(
                "unknown severity \"{other}\": use error, warning, info or hint"
            ))),
        },
        _ => Err(error(
            "severity must be 1 to 4 or one of error, warning, info, hint",
        )),
    }
}

const fn severity_name(level: i64) -> &'static str {
    match level {
        2 => "warning",
        3 => "info",
        4 => "hint",
        _ => "error",
    }
}

fn check_diagnostic_namespace(ns: &str) -> LuaResult<()> {
    check_namespace(ns)?;
    if ns == "lsp" || ns.starts_with("lsp:") {
        return Err(error(format!(
            "diagnostic namespace \"{ns}\" is reserved for language servers"
        )));
    }
    Ok(())
}

fn target(sh: &Shared, opts: Option<&LuaTable>, allowed: &[&str]) -> LuaResult<u64> {
    if let Some(opts) = opts {
        check_fields(opts, allowed, "diagnostic options")?;
    }
    opts_target(sh, opts)
}

fn presentation(level: i64, message: &str) -> Presentation {
    let underline = StyleOverride {
        attrs: crate::layer::CellAttrs::UNDERLINE,
        ..Default::default()
    };
    let face = FaceRef::new(format!("diag.{}", severity_name(level)));
    Presentation::with_style(underline).with_adornment(
        Adornment::new(
            AnnotationStore::adornment_summary(message),
            Placement::Trailing,
        )
        .with_face(face),
    )
}

fn spec_of(snap: &super::BufSnapshot, item: &LuaTable) -> LuaResult<AnnotationSpec> {
    check_fields(item, &ITEM_FIELDS, "diagnostic")?;
    let level = severity(&item.get::<LuaValue>("severity")?)?;
    let message = item
        .get::<Option<String>>("message")?
        .ok_or_else(|| error("diagnostic needs a message"))?;
    let range = item
        .get::<Option<LuaTable>>("range")?
        .ok_or_else(|| error("diagnostic needs a range"))?;
    let (start, stop) = span_bytes(snap, &range)?;
    let mut payload = Value::map();
    payload.set("severity", Value::Int(level));
    payload.set(
        "tooltip",
        Value::Str(format!("[{}] {}", severity_name(level), message.trim())),
    );
    if let Some(source) = item.get::<Option<String>>("source")? {
        payload.set("source", Value::Str(source));
    }
    match item.get::<LuaValue>("code")? {
        LuaValue::Nil => {}
        LuaValue::String(code) => payload.set("code", Value::Str(code.to_str()?.to_string())),
        LuaValue::Integer(code) => payload.set("code", Value::Int(code)),
        other => {
            return Err(error(format!(
                "diagnostic code must be a string or an integer, got {}",
                other.type_name()
            )))
        }
    }
    if let Some(related) = item.get::<Option<LuaTable>>("related")? {
        payload.set("related", value_from_lua_table(&related)?);
    }
    let presentation = presentation(level, &message);
    payload.set("message", Value::Str(message));
    Ok(AnnotationSpec {
        kind: KIND.to_string(),
        anchor: AnnotationAnchorSpec::Range(start, stop),
        payload,
        presentation: Some(presentation),
        actions: Vec::new(),
        visible: true,
        stickiness: None,
    })
}

fn set(sh: &Shared, ns: &str, list: &LuaTable, opts: Option<&LuaTable>) -> LuaResult<()> {
    check_diagnostic_namespace(ns)?;
    let buf = target(sh, opts, &BUF_ONLY)?;
    let specs = {
        let state = sh.borrow();
        let snap = open_for_write(&state, buf, "set diagnostics")?;
        list.sequence_values::<LuaTable>()
            .map(|item| spec_of(snap, &item?))
            .collect::<LuaResult<Vec<_>>>()?
    };
    queue_set(&mut sh.borrow_mut(), buf, ns.to_string(), specs);
    Ok(())
}

fn clear(sh: &Shared, ns: &str, opts: Option<&LuaTable>) -> LuaResult<()> {
    check_diagnostic_namespace(ns)?;
    let buf = target(sh, opts, &BUF_ONLY)?;
    open_for_write(&sh.borrow(), buf, "clear diagnostics")?;
    queue_set(&mut sh.borrow_mut(), buf, ns.to_string(), Vec::new());
    Ok(())
}

#[derive(Default)]
struct Query {
    ns: Option<String>,
    severity: Option<i64>,
}

impl Query {
    fn parse(sh: &Shared, opts: Option<&LuaTable>) -> LuaResult<(u64, Self)> {
        let buf = target(sh, opts, &QUERY_FIELDS)?;
        let Some(opts) = opts else {
            return Ok((buf, Self::default()));
        };
        let ns = opts.get::<Option<String>>("ns")?.map(|ns| {
            if ns.contains('/') || ns == "lsp" || ns.starts_with("lsp:") {
                ns
            } else {
                let caller = sh.borrow().current_plugin.clone();
                format!("{}/{ns}", caller.as_deref().unwrap_or("user"))
            }
        });
        let severity = match opts.get::<LuaValue>("severity")? {
            LuaValue::Nil => None,
            value => Some(severity(&value)?),
        };
        Ok((buf, Self { ns, severity }))
    }

    fn matches(&self, entry: &Entry) -> bool {
        self.severity.is_none_or(|level| entry.severity == level)
            && self.ns.as_deref().is_none_or(|ns| {
                let lsp = ns == "lsp" || ns.starts_with("lsp:");
                if lsp {
                    entry.ns.as_deref() == Some("lsp")
                } else {
                    entry.ns.as_deref() == Some(ns)
                }
            })
    }
}

struct Entry {
    id: Option<u64>,
    ns: Option<String>,
    severity: i64,
    message: String,
    source: Option<String>,
    code: Option<Value>,
    related: Option<Value>,
    start: (i64, i64),
    stop: (i64, i64),
}

fn plugin_entry(buffer: &crate::buffer::TextBuffer, view: &super::AnnotationView) -> Entry {
    let severity = match view.payload.get("severity") {
        Some(Value::Int(level)) => *level,
        _ => 1,
    };
    let (start, stop) = match view.anchor {
        "line" => ((lua_int(view.start + 1), 0), (lua_int(view.start + 1), 0)),
        "point" => (row_col(buffer, view.start), row_col(buffer, view.start)),
        _ => (row_col(buffer, view.start), row_col(buffer, view.end)),
    };
    Entry {
        id: Some(view.id),
        ns: view
            .namespace
            .as_ref()
            .map(|ns| format!("{}/{ns}", view.plugin.as_deref().unwrap_or(view.owner))),
        severity,
        message: view
            .payload
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        source: view
            .payload
            .get("source")
            .and_then(Value::as_str)
            .map(str::to_string),
        code: view.payload.get("code").cloned(),
        related: view.payload.get("related").cloned(),
        start,
        stop,
    }
}

fn collect(state: &LuaSharedState, buf: u64, query: &Query) -> LuaResult<Vec<Entry>> {
    let snap = state
        .snapshot(buf)
        .ok_or_else(|| state.missing(buf, format!("buffer {buf} is closed")))?;
    let mut entries: Vec<Entry> = snap
        .annotations
        .iter()
        .filter(|view| &*view.kind == KIND)
        .map(|view| plugin_entry(&snap.buffer, view))
        .collect();
    #[cfg(feature = "lsp")]
    let published = snap.meta.file_path.as_deref().and_then(|path| {
        let uri = crate::lsp::protocol::path_to_uri(std::path::Path::new(path));
        state
            .lsp_diagnostics
            .get(&crate::lsp::protocol::normalize_uri(&uri))
    });
    #[cfg(feature = "lsp")]
    if let Some(published) = published {
        entries.extend(published.iter().map(|(line, col, level, message)| {
            let at = (i64::from(*line) + 1, i64::from(*col));
            Entry {
                id: None,
                ns: Some("lsp".to_string()),
                severity: i64::from(*level),
                message: message.clone(),
                source: None,
                code: None,
                related: None,
                start: at,
                stop: at,
            }
        }));
    }
    entries.retain(|entry| query.matches(entry));
    entries.sort_by_key(|entry| entry.start);
    Ok(entries)
}

fn entry_table(lua: &Lua, buf: u64, entry: Entry) -> LuaResult<LuaTable> {
    let table = lua.create_table()?;
    table.set("buf", lua_int(buf))?;
    table.set("id", entry.id)?;
    table.set("ns", entry.ns)?;
    table.set("severity", entry.severity)?;
    table.set("message", entry.message)?;
    table.set("source", entry.source)?;
    for (key, value) in [("code", entry.code), ("related", entry.related)] {
        if let Some(value) = value {
            table.set(key, value_into_lua(value, lua)?)?;
        }
    }
    let range = lua.create_table()?;
    range.set("start", position(lua, entry.start)?)?;
    range.set("stop", position(lua, entry.stop)?)?;
    table.set("range", range)?;
    Ok(table)
}

fn position(lua: &Lua, (row, col): (i64, i64)) -> LuaResult<LuaTable> {
    let table = lua.create_table()?;
    table.set("row", row)?;
    table.set("col", col)?;
    Ok(table)
}

fn get(lua: &Lua, sh: &Shared, opts: Option<&LuaTable>) -> LuaResult<LuaTable> {
    let (buf, query) = Query::parse(sh, opts)?;
    let entries = collect(&sh.borrow(), buf, &query)?;
    let out = lua.create_table()?;
    for entry in entries {
        out.push(entry_table(lua, buf, entry)?)?;
    }
    Ok(out)
}

fn count(sh: &Shared, opts: Option<&LuaTable>) -> LuaResult<usize> {
    let (buf, query) = Query::parse(sh, opts)?;
    let total = collect(&sh.borrow(), buf, &query)?.len();
    Ok(total)
}

fn navigate(sh: &Shared, name: &str, action: &str, opts: Option<&LuaTable>) -> LuaResult<()> {
    let api = format!("rift.diagnostic.{name}");
    if let Some(opts) = opts {
        check_fields(opts, &BUF_ONLY, &api)?;
        if let Some(buf) = opts_buf(Some(opts))? {
            let wanted = buf_or_current(sh, Some(buf))?;
            if wanted != sh.borrow().current_id() {
                return Err(error(format!(
                    "{api} on a buffer other than the current one is not supported yet"
                )));
            }
        }
    }
    let action = parse_action(&api, action)?;
    sh.borrow_mut()
        .mutations
        .push(PluginMutation::ExecAction(action));
    Ok(())
}
