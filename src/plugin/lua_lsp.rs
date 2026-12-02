use super::LuaHost;
#[cfg(feature = "lsp")]
use super::{lua_int, lua_to_json, LspClientInfo, LuaSharedState};
#[cfg(feature = "lsp")]
use crate::action::{Action, EditorAction};
#[cfg(feature = "lsp")]
use crate::plugin::PluginMutation;
use mlua::prelude::*;
#[cfg(feature = "lsp")]
use std::cell::RefCell;
#[cfg(feature = "lsp")]
use std::rc::Rc;
#[cfg(feature = "lsp")]
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(feature = "lsp")]
static NEXT_LSP_REQUEST_ID: AtomicU64 = AtomicU64::new(1);

impl LuaHost {
    // rift.lsp - Language Server Protocol sub-table
    #[cfg(feature = "lsp")]
    pub(super) fn register_lsp(
        lua: &Lua,
        api: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        let lsp = lua.create_table()?;

        // rift.lsp.register({ language, command, args?, extensions?, root_markers?, capabilities? })
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, tbl: LuaTable| {
                let language: String = tbl.get("language")?;
                let command: String = tbl.get("command")?;
                let args: Vec<String> = tbl.get::<Option<LuaTable>>("args")?.map_or_default(|t| {
                    t.sequence_values::<String>()
                        .filter_map(std::result::Result::ok)
                        .collect()
                });
                tbl.get::<Option<LuaTable>>("extensions")?;
                let root_markers: Vec<String> =
                    tbl.get::<Option<LuaTable>>("root_markers")?.map_or_else(
                        || vec![".git".to_string()],
                        |t| {
                            t.sequence_values::<String>()
                                .filter_map(std::result::Result::ok)
                                .collect()
                        },
                    );
                let capabilities: Vec<crate::lsp::config::LspCapability> = tbl
                    .get::<Option<LuaTable>>("capabilities")?
                    .map_or_default(|t| {
                        t.sequence_values::<String>()
                            .filter_map(std::result::Result::ok)
                            .filter_map(|s| crate::lsp::config::LspCapability::parse(&s))
                            .collect()
                    });
                let initialization_options = tbl
                    .get::<Option<LuaValue>>("initialization_options")?
                    .and_then(|v| lua_to_json(v).ok());
                let keep_alive = tbl.get::<Option<bool>>("keep_alive")?.unwrap_or(true);
                sh.borrow_mut()
                    .mutations
                    .push(PluginMutation::LspRegisterServer {
                        language,
                        config: crate::lsp::config::LspServerConfig {
                            command,
                            args,
                            root_markers,
                            capabilities,
                            initialization_options,
                            keep_alive,
                        },
                    });
                Ok(())
            })?;
            lsp.set("register", f)?;
        }

        Self::register_lsp_actions(lua, &lsp, shared)?;
        Self::register_lsp_diagnostic_query(lua, &lsp, shared)?;
        Self::register_lsp_clients(lua, &lsp, shared)?;
        Self::register_lsp_requests(lua, &lsp, shared)?;
        api.set("lsp", lsp)?;
        Ok(())
    }

    #[cfg(feature = "lsp")]
    fn register_lsp_actions(
        lua: &Lua,
        lsp: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        for (name, action) in [
            ("goto_definition", EditorAction::LspGotoDefinition),
            ("references", EditorAction::LspReferences),
            ("hover", EditorAction::LspHover),
            ("rename_dialog", EditorAction::LspRename),
            ("format", EditorAction::LspFormat),
            ("code_action", EditorAction::LspCodeAction),
            ("diagnostic_next", EditorAction::LspDiagnosticNext),
            ("diagnostic_prev", EditorAction::LspDiagnosticPrev),
            ("diagnostics_panel", EditorAction::LspDiagnosticsPanel),
        ] {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, ()| {
                sh.borrow_mut()
                    .mutations
                    .push(PluginMutation::ExecAction(Action::Editor(action.clone())));
                Ok(())
            })?;
            lsp.set(name, f)?;
        }

        // rift.lsp.rename(new_name)
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |_, new_name: String| {
                sh.borrow_mut()
                    .mutations
                    .push(PluginMutation::LspRename { new_name });
                Ok(())
            })?;
            lsp.set("rename", f)?;
        }

        Ok(())
    }

    #[cfg(feature = "lsp")]
    fn register_lsp_diagnostic_query(
        lua: &Lua,
        lsp: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        // rift.lsp.get_diagnostics([uri]) -> array of {line, col, severity, message}
        {
            let sh = Rc::clone(shared);
            let f = lua.create_function(move |lua, uri: Option<String>| {
                let s = sh.borrow();
                let result = lua.create_table()?;
                let lookup_key = if let Some(u) = uri {
                    Some(u)
                } else {
                    s.snapshot(s.current_id())
                        .and_then(|snap| snap.meta.file_path.as_deref())
                        .map(|p| {
                            format!("file:///{}", p.replace('\\', "/").trim_start_matches('/'))
                        })
                };
                if let Some(key) = lookup_key {
                    if let Some(diags) = s.lsp_diagnostics.get(&key) {
                        for (i, (line, col, severity, message)) in diags.iter().enumerate() {
                            let entry = lua.create_table()?;
                            entry.set("line", i64::from(*line) + 1)?; // 1-indexed for Lua
                            entry.set("col", i64::from(*col))?;
                            entry.set("severity", i64::from(*severity))?;
                            entry.set("message", message.as_str())?;
                            result.set(i + 1, entry)?;
                        }
                    }
                }
                Ok(result)
            })?;
            lsp.set("get_diagnostics", f)?;
        }

        Ok(())
    }

    #[cfg(feature = "lsp")]
    fn register_lsp_clients(
        lua: &Lua,
        lsp: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        let sh = Rc::clone(shared);
        let f = lua.create_function(move |lua, opts: Option<LuaTable>| {
            let language: Option<String> = match &opts {
                Some(opts) => opts.get("language")?,
                None => None,
            };
            let state = sh.borrow();
            let buf = super::opts_buf(opts.as_ref())?
                .map(|id| state.target(Some(id)))
                .transpose()?;
            let result = lua.create_table()?;
            let matching = state.lsp_clients.iter().filter(|info| {
                language.as_ref().is_none_or(|l| *l == info.language)
                    && buf.is_none_or(|id| info.buffers.contains(&id))
            });
            for (index, info) in matching.enumerate() {
                result.set(index + 1, client_table(lua, info)?)?;
            }
            Ok(result)
        })?;
        lsp.set("clients", f)
    }

    #[cfg(feature = "lsp")]
    fn register_lsp_requests(
        lua: &Lua,
        lsp: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        lua.globals()
            .set("_rift_lsp_requests", lua.create_table()?)?;
        lua.globals()
            .set("_rift_lsp_handlers", lua.create_table()?)?;

        let sh = Rc::clone(shared);
        let request = lua.create_function(
            move |lua,
                  (method, params, callback, opts): (
                String,
                LuaValue,
                LuaFunction,
                Option<LuaTable>,
            )| {
                let params = lua_to_json(params).map_err(|e| {
                    LuaError::RuntimeError(format!("rift.lsp.request: params: {e}"))
                })?;
                let timeout_ms = timeout_option(opts.as_ref())?;
                let resolved = resolve_client(&sh.borrow(), opts.as_ref())?;
                match resolved {
                    Ok(client) => {
                        let token = Self::queue_lsp_request(
                            lua, &sh, client, method, params, callback, timeout_ms,
                        )?;
                        lua.pack_multi((true, lua_int(token)))
                    }
                    Err(message) => lua.pack_multi((LuaNil, message)),
                }
            },
        )?;
        lsp.set("request", request)?;

        let sh = Rc::clone(shared);
        let cancel = lua.create_function(move |lua, token: u64| {
            let requests: LuaTable = lua.globals().get("_rift_lsp_requests")?;
            if requests.contains_key(token)? {
                requests.set(token, LuaNil)?;
                sh.borrow_mut()
                    .mutations
                    .push(PluginMutation::LspCancel { token });
            }
            Ok(())
        })?;
        lsp.set("cancel", cancel)?;

        let sh = Rc::clone(shared);
        let notify = lua.create_function(
            move |lua, (method, params, opts): (String, LuaValue, Option<LuaTable>)| {
                let params = lua_to_json(params)
                    .map_err(|e| LuaError::RuntimeError(format!("rift.lsp.notify: params: {e}")))?;
                let resolved = resolve_client(&sh.borrow(), opts.as_ref())?;
                match resolved {
                    Ok(client) => {
                        sh.borrow_mut().mutations.push(PluginMutation::LspNotify {
                            client,
                            method,
                            params,
                        });
                        lua.pack_multi(())
                    }
                    Err(message) => lua.pack_multi((LuaNil, message)),
                }
            },
        )?;
        lsp.set("notify", notify)?;

        let sh = Rc::clone(shared);
        let on = lua.create_function(move |lua, (method, callback): (String, LuaFunction)| {
            let entry = Self::callback_entry(lua, &sh, callback)?;
            let handlers: LuaTable = lua.globals().get("_rift_lsp_handlers")?;
            let list = if let Some(list) = handlers.get::<Option<LuaTable>>(method.as_str())? {
                list
            } else {
                let list = lua.create_table()?;
                handlers.set(method.as_str(), list.clone())?;
                list
            };
            list.push(entry)?;
            sh.borrow_mut()
                .mutations
                .push(PluginMutation::LspSubscribe { method });
            Ok(())
        })?;
        lsp.set("on", on)
    }

    #[cfg(feature = "lsp")]
    fn queue_lsp_request(
        lua: &Lua,
        shared: &RefCell<LuaSharedState>,
        client: u64,
        method: String,
        params: serde_json::Value,
        callback: LuaFunction,
        timeout_ms: Option<u64>,
    ) -> LuaResult<u64> {
        let token = NEXT_LSP_REQUEST_ID.fetch_add(1, Ordering::Relaxed);
        let entry = Self::callback_entry(lua, shared, callback)?;
        lua.globals()
            .get::<LuaTable>("_rift_lsp_requests")?
            .set(token, entry)?;
        shared
            .borrow_mut()
            .mutations
            .push(PluginMutation::LspRequest {
                token,
                client,
                method,
                params,
                timeout_ms,
            });
        Ok(token)
    }

    #[cfg(feature = "lsp")]
    pub(super) fn drop_plugin_lsp(
        lua: &Lua,
        shared: &RefCell<LuaSharedState>,
        owner: &str,
    ) -> LuaResult<()> {
        let requests: LuaTable = lua.globals().get("_rift_lsp_requests")?;
        let stale: Vec<u64> = requests
            .pairs::<u64, LuaTable>()
            .filter_map(Result::ok)
            .filter(|(_, entry)| Self::entry_plugin(entry).as_deref() == Some(owner))
            .map(|(token, _)| token)
            .collect();
        for token in stale {
            requests.set(token, LuaNil)?;
            shared
                .borrow_mut()
                .mutations
                .push(PluginMutation::LspCancel { token });
        }
        let handlers: LuaTable = lua.globals().get("_rift_lsp_handlers")?;
        let methods: Vec<String> = handlers
            .pairs::<String, LuaTable>()
            .filter_map(Result::ok)
            .map(|(method, _)| method)
            .collect();
        for method in methods {
            let Some(list) = handlers.get::<Option<LuaTable>>(method.as_str())? else {
                continue;
            };
            let kept = lua.create_table()?;
            for entry in list.sequence_values::<LuaTable>().filter_map(Result::ok) {
                if Self::entry_plugin(&entry).as_deref() != Some(owner) {
                    kept.push(entry)?;
                }
            }
            handlers.set(method.as_str(), kept)?;
        }
        Ok(())
    }

    #[cfg(feature = "lsp")]
    pub(in crate::plugin) fn deliver_lsp_response(
        &self,
        token: u64,
        result: Result<serde_json::Value, String>,
    ) {
        let Ok(requests) = self.lua.globals().get::<LuaTable>("_rift_lsp_requests") else {
            return;
        };
        let Ok(Some(entry)) = requests.get::<Option<LuaTable>>(token) else {
            return;
        };
        let _ = requests.set(token, LuaNil);
        let plugin = Self::entry_plugin(&entry);
        if self.is_disabled(plugin.as_deref()) {
            return;
        }
        let Ok(callback) = entry.get::<LuaFunction>("fn") else {
            return;
        };
        let args = match result {
            Ok(value) => json_to_lua(&self.lua, &value).map(|value| (LuaValue::Nil, value)),
            Err(message) => self
                .lua
                .create_string(&message)
                .map(|message| (LuaValue::String(message), LuaValue::Nil)),
        };
        let outcome = args.and_then(|args| {
            self.call_plugin(plugin.as_deref(), Self::AUTO_DISPATCH_BUDGET, || {
                callback.call::<()>(args)
            })
        });
        if let Err(error) = outcome {
            self.report_error(plugin.as_deref(), "lsp.request", &error);
        }
    }

    #[cfg(feature = "lsp")]
    pub(in crate::plugin) fn deliver_lsp_notification(
        &self,
        client: u64,
        method: &str,
        params: &serde_json::Value,
    ) {
        let Ok(handlers) = self.lua.globals().get::<LuaTable>("_rift_lsp_handlers") else {
            return;
        };
        let Ok(Some(list)) = handlers.get::<Option<LuaTable>>(method) else {
            return;
        };
        let entries: Vec<LuaTable> = list
            .sequence_values::<LuaTable>()
            .filter_map(Result::ok)
            .collect();
        for entry in entries {
            let plugin = Self::entry_plugin(&entry);
            if self.is_disabled(plugin.as_deref()) {
                continue;
            }
            let Ok(callback) = entry.get::<LuaFunction>("fn") else {
                continue;
            };
            let outcome = self.lsp_notification_args(client, params).and_then(|args| {
                self.call_plugin(plugin.as_deref(), Self::AUTO_DISPATCH_BUDGET, || {
                    callback.call::<()>(args)
                })
            });
            if let Err(error) = outcome {
                self.report_error(plugin.as_deref(), "lsp.on", &error);
            }
        }
    }

    #[cfg(feature = "lsp")]
    fn lsp_notification_args(
        &self,
        client: u64,
        params: &serde_json::Value,
    ) -> LuaResult<(LuaValue, LuaTable)> {
        let info = self.shared.borrow().lsp_client(client).cloned();
        let table = if let Some(info) = info {
            client_table(&self.lua, &info)?
        } else {
            let table = self.lua.create_table()?;
            table.set("id", lua_int(client))?;
            table
        };
        Ok((json_to_lua(&self.lua, params)?, table))
    }

    #[cfg(not(feature = "lsp"))]
    pub(super) fn register_lsp_stub(lua: &Lua, api: &LuaTable) -> LuaResult<()> {
        let lsp = lua.create_table()?;
        let unavailable = lua.create_function(|_, _: LuaMultiValue| -> LuaResult<()> {
            Err(LuaError::RuntimeError("lsp feature not compiled in".into()))
        })?;
        for (name, _) in crate::plugin::api_decl::API {
            if let Some(name) = name.strip_prefix("lsp.") {
                lsp.set(name, unavailable.clone())?;
            }
        }
        api.set("lsp", lsp)?;
        Ok(())
    }
}

#[cfg(feature = "lsp")]
impl LuaSharedState {
    pub(super) fn lsp_client(&self, id: u64) -> Option<&LspClientInfo> {
        self.lsp_clients.iter().find(|info| info.id == id)
    }
}

#[cfg(feature = "lsp")]
pub(super) fn client_id(value: &LuaValue) -> LuaResult<u64> {
    let id = match value {
        LuaValue::Integer(id) => Some(*id),
        LuaValue::Table(table) => table.get::<Option<i64>>("id")?,
        other => {
            return Err(LuaError::RuntimeError(format!(
                "expected lsp client id or table, got {}",
                other.type_name()
            )))
        }
    };
    id.and_then(|id| u64::try_from(id).ok())
        .ok_or_else(|| LuaError::RuntimeError("invalid lsp client".into()))
}

#[cfg(feature = "lsp")]
fn client_table(lua: &Lua, info: &LspClientInfo) -> LuaResult<LuaTable> {
    let table = lua.create_table()?;
    table.set("id", lua_int(info.id))?;
    table.set("name", info.name.as_str())?;
    table.set("language", info.language.as_str())?;
    table.set("root", info.root.as_deref())?;
    table.set(
        "capabilities",
        lua.create_sequence_from(info.capabilities.iter().copied())?,
    )?;
    table.set("state", info.state)?;
    table.set("encoding", info.encoding)?;
    Ok(table)
}

#[cfg(feature = "lsp")]
fn timeout_option(opts: Option<&LuaTable>) -> LuaResult<Option<u64>> {
    let Some(opts) = opts else {
        return Ok(None);
    };
    match opts.get::<Option<u64>>("timeout_ms")? {
        Some(0) => Err(LuaError::RuntimeError("timeout_ms must be positive".into())),
        other => Ok(other),
    }
}

#[cfg(feature = "lsp")]
fn resolve_client(
    state: &LuaSharedState,
    opts: Option<&LuaTable>,
) -> LuaResult<Result<u64, String>> {
    let explicit = match opts {
        Some(opts) => opts.get::<LuaValue>("client")?,
        None => LuaValue::Nil,
    };
    if !explicit.is_nil() {
        let id = client_id(&explicit)?;
        return state
            .lsp_client(id)
            .map(|info| Ok(info.id))
            .ok_or_else(|| LuaError::RuntimeError(format!("unknown lsp client {id}")));
    }
    let buf = state.target(super::opts_buf(opts)?)?;
    Ok(state
        .lsp_clients
        .iter()
        .find(|info| info.buffers.contains(&buf))
        .map(|info| info.id)
        .ok_or_else(|| format!("no lsp client for buffer {buf}")))
}

#[cfg(feature = "lsp")]
fn json_to_lua(lua: &Lua, value: &serde_json::Value) -> LuaResult<LuaValue> {
    use serde_json::Value;
    Ok(match value {
        Value::Null => LuaValue::Nil,
        Value::Bool(b) => LuaValue::Boolean(*b),
        Value::Number(n) => n.as_i64().map_or_else(
            || LuaValue::Number(n.as_f64().unwrap_or(f64::NAN)),
            LuaValue::Integer,
        ),
        Value::String(s) => LuaValue::String(lua.create_string(s)?),
        Value::Array(items) => {
            let table = lua.create_table()?;
            for (index, item) in items.iter().enumerate() {
                table.set(index + 1, json_to_lua(lua, item)?)?;
            }
            LuaValue::Table(table)
        }
        Value::Object(map) => {
            let table = lua.create_table()?;
            for (key, item) in map {
                table.set(key.as_str(), json_to_lua(lua, item)?)?;
            }
            LuaValue::Table(table)
        }
    })
}
