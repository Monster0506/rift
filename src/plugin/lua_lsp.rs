use super::{lua_to_json, LuaHost, LuaSharedState};
use crate::action::{Action, EditorAction};
use crate::plugin::PluginMutation;
use mlua::prelude::*;
use std::cell::RefCell;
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
        // uri defaults to the active file; severity: 1=error, 2=warning, 3=info, 4=hint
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

    // Stand-in rift.lsp when `lsp` is off: entry points stay callable
    // (as no-ops) so a plugin referencing rift.lsp.* doesn't hard-error.
    #[cfg(not(feature = "lsp"))]
    pub(super) fn register_lsp_stub(lua: &Lua, api: &LuaTable) -> LuaResult<()> {
        let lsp = lua.create_table()?;
        let noop = lua.create_function(|_, _: LuaMultiValue| -> LuaResult<()> { Ok(()) })?;
        for name in [
            "register",
            "goto_definition",
            "references",
            "hover",
            "rename",
            "rename_dialog",
            "diagnostics_panel",
            "format",
            "code_action",
            "diagnostic_next",
            "diagnostic_prev",
        ] {
            lsp.set(name, noop.clone())?;
        }
        let empty_diagnostics =
            lua.create_function(|lua, _: LuaMultiValue| -> LuaResult<LuaTable> {
                lua.create_table()
            })?;
        lsp.set("get_diagnostics", empty_diagnostics)?;
        api.set("lsp", lsp)?;
        Ok(())
    }
}
