use super::{
    actions_api, anchor_view, annotation_view_to_table, build_presentation, diagnostic_api,
    opts_target, parse_action, LuaHost, LuaSharedState,
};
use crate::annotations::AnnotationOwner;
use crate::document::DocumentId;
use crate::plugin::lua_state::AnnotationView;
use crate::plugin::lua_value::{lua_index, value_from_lua_table};
use crate::plugin::{AnnotationScope, PluginMutation};
use mlua::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

impl LuaHost {
    pub(super) fn register_annotations(
        lua: &Lua,
        api: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        Self::register_annotation_namespace(lua, api, shared)?;
        diagnostic_api::register(lua, api, shared)?;
        let annotations = lua.create_table()?;
        Self::register_annotation_add(lua, &annotations, shared)?;
        Self::register_annotation_edits(lua, &annotations, shared)?;
        Self::register_annotation_queries(lua, &annotations, shared)?;
        Self::register_annotation_hooks(lua, &annotations, shared)?;
        api.set("annotations", annotations)?;
        Ok(())
    }

    fn register_annotation_add(
        lua: &Lua,
        annotations: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, opts: LuaTable| {
                let kind: String = opts.get("kind")?;
                let line: Option<i64> = opts.get("line")?;
                let point: Option<i64> = opts.get("point")?;
                let range: Option<LuaTable> = opts.get("range")?;
                let anchor = if let Some(l) = line {
                    crate::plugin::AnnotationAnchorSpec::Line(lua_index(l))
                } else if let Some(p) = point {
                    crate::plugin::AnnotationAnchorSpec::Point(lua_index(p))
                } else if let Some(r) = range {
                    let s: i64 = r.get(1)?;
                    let e: i64 = r.get(2)?;
                    crate::plugin::AnnotationAnchorSpec::Range(lua_index(s), lua_index(e))
                } else {
                    return Err(mlua::Error::RuntimeError(
                        "annotation needs line, point, or range".into(),
                    ));
                };
                let payload = match opts.get::<LuaValue>("payload")? {
                    LuaValue::Table(t) => value_from_lua_table(&t)?,
                    _ => crate::annotations::value::Value::Null,
                };
                let presentation = build_presentation(&opts)?;
                let mut actions = Vec::new();
                if let Some(acts) = opts.get::<Option<LuaTable>>("actions")? {
                    for a in acts.sequence_values::<LuaTable>() {
                        let a = a?;
                        let verb: String = a.get("verb")?;
                        let default: bool = a.get("default").unwrap_or(false);
                        actions.push((verb, default));
                    }
                }
                let visible: bool = opts.get::<Option<bool>>("visible")?.unwrap_or(true);
                let stickiness: Option<String> = opts.get("stickiness")?;
                let owner: Option<String> = opts.get("owner")?;
                let buf = opts_target(&sh, Some(&opts))?;
                let id = {
                    let mut s = sh.borrow_mut();
                    let owner = crate::plugin::annotation_owner(
                        owner.as_deref(),
                        s.current_plugin.as_deref(),
                    );
                    let id = s.bufs.get(&buf).map_or(1, |snap| snap.next_annotation_id);
                    let (anchor_name, start, end) = anchor_view(&anchor);
                    let view = AnnotationView {
                        id,
                        kind: Arc::from(kind.as_str()),
                        owner: owner.as_str(),
                        plugin: match &owner {
                            AnnotationOwner::Plugin(name) => Some(Arc::clone(name)),
                            _ => None,
                        },
                        namespace: None,
                        anchor: anchor_name,
                        start,
                        end,
                        payload: payload.clone(),
                        visible,
                        interactive: !actions.is_empty(),
                    };
                    s.edit_local_snapshot(buf, |snap| {
                        snap.next_annotation_id += 1;
                        snap.annotations.push(view);
                    });
                    s.mutations.push(PluginMutation::AddAnnotation {
                        buf: DocumentId::new(buf),
                        id,
                        kind,
                        anchor,
                        payload,
                        presentation,
                        actions,
                        visible,
                        stickiness,
                        owner,
                        namespace: None,
                    });
                    id
                };
                Ok(id)
            })?;
            annotations.set("add", f)?;
        }

        Ok(())
    }

    fn register_annotation_edits(
        lua: &Lua,
        annotations: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, (id, opts): (u64, Option<LuaTable>)| {
                let buf = opts_target(&sh, opts.as_ref())?;
                let mut s = sh.borrow_mut();
                s.edit_local_snapshot(buf, |snap| snap.annotations.retain(|v| v.id != id));
                s.mutations.push(PluginMutation::RemoveAnnotation {
                    buf: DocumentId::new(buf),
                    id,
                });
                Ok(())
            })?;
            annotations.set("remove", f)?;
        }

        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, (id, opts): (u64, LuaTable)| {
                let payload = match opts.get::<LuaValue>("payload")? {
                    LuaValue::Table(t) => Some(value_from_lua_table(&t)?),
                    _ => None,
                };
                let visible: Option<bool> = opts.get("visible")?;
                let presentation = build_presentation(&opts)?;
                let buf = opts_target(&sh, Some(&opts))?;
                let mut s = sh.borrow_mut();
                s.edit_local_snapshot(buf, |snap| {
                    if let Some(view) = snap.annotations.iter_mut().find(|v| v.id == id) {
                        if let Some(p) = &payload {
                            view.payload = p.clone();
                        }
                        if let Some(v) = visible {
                            view.visible = v;
                        }
                    }
                });
                s.mutations.push(PluginMutation::UpdateAnnotation {
                    buf: DocumentId::new(buf),
                    id,
                    payload,
                    visible,
                    presentation,
                    scope: AnnotationScope::Unrestricted,
                });
                Ok(())
            })?;
            annotations.set("update", f)?;
        }

        Ok(())
    }

    fn register_annotation_queries(
        lua: &Lua,
        annotations: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |lua, (id, opts): (u64, Option<LuaTable>)| {
                let buf = opts_target(&sh, opts.as_ref())?;
                let s = sh.borrow();
                match s.annotations(buf).iter().find(|v| v.id == id) {
                    Some(v) => Ok(Some(annotation_view_to_table(lua, v)?)),
                    None => Ok(None),
                }
            })?;
            annotations.set("get", f)?;
        }

        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |lua, (offset, opts): (i64, Option<LuaTable>)| {
                let off = lua_index(offset);
                let buf = opts_target(&sh, opts.as_ref())?;
                let s = sh.borrow();
                let out = lua.create_table()?;
                let mut i = 1;
                for v in s.annotations(buf) {
                    let hit = match v.anchor {
                        "point" => v.start == off,
                        "range" => v.start <= off && off < v.end,
                        _ => false,
                    };
                    if hit {
                        out.set(i, annotation_view_to_table(lua, v)?)?;
                        i += 1;
                    }
                }
                Ok(out)
            })?;
            annotations.set("at", f)?;
        }

        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(
                move |lua, (start, end_, opts): (i64, i64, Option<LuaTable>)| {
                    let s0 = lua_index(start);
                    let e0 = usize::try_from(end_.max(start)).unwrap_or(usize::MAX);
                    let buf = opts_target(&sh, opts.as_ref())?;
                    let s = sh.borrow();
                    let out = lua.create_table()?;
                    let mut i = 1;
                    for v in s.annotations(buf) {
                        let hit = match v.anchor {
                            "point" => v.start >= s0 && v.start < e0,
                            "range" => v.start < e0 && v.end > s0,
                            _ => false,
                        };
                        if hit {
                            out.set(i, annotation_view_to_table(lua, v)?)?;
                            i += 1;
                        }
                    }
                    Ok(out)
                },
            )?;
            annotations.set("in_range", f)?;
        }

        {
            let sh = Rc::clone(shared);
            let f =
                lua.create_function(move |lua, (prefix, opts): (String, Option<LuaTable>)| {
                    let buf = opts_target(&sh, opts.as_ref())?;
                    let s = sh.borrow();
                    let out = lua.create_table()?;
                    let matching = s
                        .annotations(buf)
                        .iter()
                        .filter(|v| v.kind.starts_with(&prefix));
                    for (i, v) in (1..).zip(matching) {
                        out.set(i, annotation_view_to_table(lua, v)?)?;
                    }
                    Ok(out)
                })?;
            annotations.set("by_kind", f)?;
        }

        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, (prefix, opts): (String, Option<LuaTable>)| {
                let buf = opts_target(&sh, opts.as_ref())?;
                let mut s = sh.borrow_mut();
                s.edit_local_snapshot(buf, |snap| {
                    snap.annotations.retain(|v| !v.kind.starts_with(&prefix));
                });
                s.mutations.push(PluginMutation::ClearAnnotations {
                    buf: DocumentId::new(buf),
                    kind_prefix: prefix,
                });
                Ok(())
            })?;
            annotations.set("clear", f)?;
        }

        Ok(())
    }

    fn register_annotation_hooks(
        lua: &Lua,
        annotations: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(
                move |lua, (kind, verb, handler): (String, String, LuaFunction)| {
                    bind_handler(lua, &sh, kind, verb, handler)
                },
            )?;
            annotations.set("on_action", f)?;
        }
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(
                move |lua, (kind, verb, command): (String, String, String)| {
                    bind_command(lua, &sh, kind, verb, command)
                },
            )?;
            annotations.set("bind_command", f)?;
        }
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |lua, (kind, opts): (String, LuaTable)| {
                register_kind(lua, &sh, kind, &opts)
            })?;
            annotations.set("register_kind", f)?;
        }
        for (method, table_name) in CURSOR_HOOKS {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |lua, (kind, handler): (String, LuaFunction)| {
                set_cursor_hook(lua, &sh, table_name, kind, handler)
            })?;
            annotations.set(method, f)?;
        }

        Ok(())
    }

    fn register_annotation_namespace(
        lua: &Lua,
        api: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        let annotation = lua.create_table()?;
        let sh = Rc::clone(shared);
        annotation.set(
            "register_kind",
            lua.create_function(move |lua, (kind, opts): (String, LuaTable)| {
                register_kind(lua, &sh, kind, &opts)
            })?,
        )?;
        let sh = Rc::clone(shared);
        annotation.set(
            "on_action",
            lua.create_function(
                move |lua, (kind, verb, target): (String, String, LuaValue)| {
                    on_action(lua, &sh, kind, verb, target)
                },
            )?,
        )?;
        for (method, table_name) in CURSOR_HOOKS {
            let sh = Rc::clone(shared);
            annotation.set(
                method,
                lua.create_function(move |lua, (kind, handler): (String, LuaFunction)| {
                    set_cursor_hook(lua, &sh, table_name, kind, handler)
                })?,
            )?;
        }
        api.set("annotation", annotation)
    }
}

const CURSOR_HOOKS: [(&str, &str); 2] = [
    ("on_enter", "_rift_enter_handlers"),
    ("on_leave", "_rift_leave_handlers"),
];

type Shared = Rc<RefCell<LuaSharedState>>;

fn bind_handler(
    lua: &Lua,
    sh: &Shared,
    kind: String,
    verb: String,
    handler: LuaFunction,
) -> LuaResult<()> {
    let key = format!("{kind}\u{0}{verb}");
    let handlers: LuaTable = lua.globals().get("_rift_action_handlers")?;
    handlers.set(key, LuaHost::callback_entry(lua, sh, handler)?)?;
    let owner = sh.borrow().current_plugin.clone();
    sh.borrow_mut()
        .mutations
        .push(PluginMutation::RegisterAnnotationAction {
            kind,
            verb,
            command: None,
            owner,
        });
    Ok(())
}

fn bind_command(
    lua: &Lua,
    sh: &Shared,
    kind: String,
    verb: String,
    command: String,
) -> LuaResult<()> {
    let owner = LuaHost::resource_owner(
        lua,
        sh,
        "_rift_annotation_bindings",
        &format!("{kind}\u{0}{verb}"),
    )?;
    sh.borrow_mut()
        .mutations
        .push(PluginMutation::RegisterAnnotationAction {
            kind,
            verb,
            command: Some(command),
            owner,
        });
    Ok(())
}

fn on_action(
    lua: &Lua,
    sh: &Shared,
    kind: String,
    verb: String,
    target: LuaValue,
) -> LuaResult<()> {
    const API: &str = "rift.annotation.on_action";
    match target {
        LuaValue::Function(handler) => bind_handler(lua, sh, kind, verb, handler),
        LuaValue::String(text) => {
            let id = text.to_str()?.to_string();
            let Ok(resolved) = actions_api::resolve_action(lua, API, &id) else {
                return bind_command(lua, sh, kind, verb, id);
            };
            let action = parse_action(API, &resolved)?;
            let queue = Rc::clone(sh);
            let run = lua.create_function(move |_, _: LuaMultiValue| {
                queue
                    .borrow_mut()
                    .mutations
                    .push(PluginMutation::ExecAction(action.clone()));
                Ok(())
            })?;
            bind_handler(lua, sh, kind, verb, run)
        }
        other => Err(LuaError::RuntimeError(format!(
            "{API}: handler must be a function, an action id or a command, got {}",
            other.type_name()
        ))),
    }
}

fn register_kind(lua: &Lua, sh: &Shared, kind: String, opts: &LuaTable) -> LuaResult<()> {
    let presentation = build_presentation(opts)?;
    let description: Option<String> = opts.get("description").ok().flatten();
    let owner = LuaHost::resource_owner(lua, sh, "_rift_annotation_kinds", &kind)?;
    sh.borrow_mut()
        .mutations
        .push(PluginMutation::RegisterKindDefaults {
            kind,
            presentation,
            description,
            owner,
        });
    Ok(())
}

fn set_cursor_hook(
    lua: &Lua,
    sh: &Shared,
    table_name: &str,
    kind: String,
    handler: LuaFunction,
) -> LuaResult<()> {
    let handlers: LuaTable = lua.globals().get(table_name)?;
    handlers.set(kind, LuaHost::callback_entry(lua, sh, handler)?)?;
    Ok(())
}
