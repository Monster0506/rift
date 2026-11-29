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
