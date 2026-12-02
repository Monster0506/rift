#[cfg(feature = "terminal_emulation")]
pub(super) use self::live::register;
#[cfg(not(feature = "terminal_emulation"))]
pub(super) use self::stub::register;

#[cfg(not(feature = "terminal_emulation"))]
mod stub {
    use super::super::LuaSharedState;
    use mlua::prelude::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    pub(in super::super) fn register(
        lua: &Lua,
        api: &LuaTable,
        _shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        let term = lua.create_table()?;
        for name in ["open", "of", "list"] {
            term.set(
                name,
                lua.create_function(|_, _: LuaMultiValue| -> LuaResult<()> {
                    Err(LuaError::RuntimeError(
                        "not supported: terminal emulation is not compiled in".into(),
                    ))
                })?,
            )?;
        }
        api.set("term", term)
    }
}

#[cfg(feature = "terminal_emulation")]
mod live {
    use super::super::{handles_api, windows_api, LuaSharedState};
    use crate::document::DocumentId;
    use crate::plugin::lua_value::{interned, lua_int};
    use crate::plugin::PluginMutation;
    use crate::term::terminal::{Process, TermInfo, TermRow, TerminalLive};
    use crate::term::TerminalSpec;
    use mlua::prelude::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    const REGISTRY_KEY: &str = "rift.term_handles";
    const MAX_ROWS: usize = 5000;
    const KIND: &str = "terminal";

    type Shared = Rc<RefCell<LuaSharedState>>;

    struct TermHandle {
        id: u64,
    }

    pub(in super::super) fn register(lua: &Lua, api: &LuaTable, shared: &Shared) -> LuaResult<()> {
        let term = lua.create_table()?;
        let sh = Rc::clone(shared);
        term.set(
            "open",
            lua.create_function(move |lua, opts: Option<LuaTable>| open(lua, &sh, opts.as_ref()))?,
        )?;
        let sh = Rc::clone(shared);
        term.set(
            "of",
            lua.create_function(move |lua, buf: handles_api::BufArg| {
                if is_terminal(&sh.borrow(), buf.0) {
                    term_value(lua, buf.0).map(Some)
                } else {
                    Ok(None)
                }
            })?,
        )?;
        let sh = Rc::clone(shared);
        term.set(
            "list",
            lua.create_function(move |lua, ()| {
                let mut ids: Vec<u64> = {
                    let state = sh.borrow();
                    state
                        .bufs
                        .keys()
                        .copied()
                        .filter(|&id| is_terminal(&state, id))
                        .collect()
                };
                ids.sort_unstable();
                let handles = lua.create_table()?;
                for id in ids {
                    handles.push(term_value(lua, id)?)?;
                }
                Ok(handles)
            })?,
        )?;
        api.set("term", term)
    }

    fn is_terminal(state: &LuaSharedState, id: u64) -> bool {
        state
            .snapshot(id)
            .is_some_and(|snap| snap.meta.kind == KIND)
    }

    fn term_value(lua: &Lua, id: u64) -> LuaResult<LuaAnyUserData> {
        interned(lua, REGISTRY_KEY, id, || TermHandle { id })
    }

    fn string_list(opts: &LuaTable, key: &str) -> LuaResult<Vec<String>> {
        match opts.get::<Option<LuaTable>>(key)? {
            Some(table) => table.sequence_values::<String>().collect(),
            None => Ok(Vec::new()),
        }
    }

    fn spec_from(opts: &LuaTable) -> LuaResult<(TerminalSpec, Option<u64>)> {
        let program = opts.get::<Option<String>>("cmd")?;
        let args = string_list(opts, "args")?;
        if program.is_none() && !args.is_empty() {
            return Err(LuaError::RuntimeError(
                "rift.term.open: args requires cmd".into(),
            ));
        }
        let env = match opts.get::<Option<LuaTable>>("env")? {
            Some(env) => env.pairs::<String, String>().collect::<LuaResult<_>>()?,
            None => Vec::new(),
        };
        let win = opts
            .get::<Option<windows_api::WinArg>>("win")?
            .map(|win| win.0);
        let spec = TerminalSpec {
            program,
            args,
            cwd: opts
                .get::<Option<String>>("cwd")?
                .map(std::path::PathBuf::from),
            env,
            history: None,
        };
        Ok((spec, win))
    }

    fn open(lua: &Lua, shared: &Shared, opts: Option<&LuaTable>) -> LuaResult<LuaAnyUserData> {
        let (spec, win) = match opts {
            Some(opts) => spec_from(opts)?,
            None => (TerminalSpec::default(), None),
        };
        let title = spec
            .program
            .as_deref()
            .and_then(|program| std::path::Path::new(program).file_name())
            .and_then(std::ffi::OsStr::to_str)
            .unwrap_or(KIND)
            .to_string();
        let mut state = shared.borrow_mut();
        if let Some(win) = win {
            if !state.win_list.iter().any(|entry| entry.id == win) {
                return Err(LuaError::RuntimeError(format!("no open window {win}")));
            }
        }
        let id = state.reserve_local_buf(KIND, Some(&title), &[], false, None)?;
        state.mutations.push(PluginMutation::OpenTerminal {
            id: DocumentId::new(id),
            spec,
        });
        if let Some(win) = win {
            state.mutations.push(PluginMutation::SetWindowBuffer {
                win,
                buf: DocumentId::new(id),
            });
        }
        drop(state);
        term_value(lua, id)
    }

    fn live_of(lua: &Lua, id: u64) -> LuaResult<TerminalLive> {
        let shared = handles_api::shared_state(lua)?;
        let state = shared.borrow();
        if state.snapshot(id).is_none() {
            return Err(state.missing(id, format!("buffer {id} is closed")));
        }
        state.terminals.get(&id).cloned().ok_or_else(|| {
            LuaError::RuntimeError(format!(
                "terminal {id} has not started yet; continue from rift.schedule"
            ))
        })
    }

    fn info_table(lua: &Lua, id: u64, info: &TermInfo) -> LuaResult<LuaTable> {
        let table = lua.create_table()?;
        table.set("buf", handles_api::buf_value(lua, id)?)?;
        table.set("rows", lua_int(info.rows))?;
        table.set("cols", lua_int(info.cols))?;
        table.set("history", lua_int(info.history))?;
        table.set("history_limit", lua_int(info.history_limit))?;
        table.set("lines", lua_int(info.lines()))?;
        table.set("screen_top", lua_int(info.history + 1))?;
        let cursor = lua.create_table()?;
        cursor.set("row", lua_int(info.cursor.0))?;
        cursor.set("col", lua_int(info.cursor.1))?;
        table.set("cursor", cursor)?;
        table.set("alt_screen", info.alt_screen)?;
        table.set("total_scrolled", lua_int(info.counters.total_scrolled))?;
        table.set("epoch", lua_int(info.counters.epoch))?;
        match info.process {
            Process::Running => table.set("exited", false)?,
            Process::Exited(code) => {
                table.set("exited", true)?;
                if let Some(code) = code {
                    table.set("exit_code", i64::from(code))?;
                }
            }
        }
        Ok(table)
    }

    fn row_table(lua: &Lua, row: &TermRow) -> LuaResult<LuaTable> {
        let table = lua.create_table_with_capacity(0, 3)?;
        table.set("text", lua.create_string(&row.text)?)?;
        table.set("wrapped", row.wrapped)?;
        let spans = lua.create_table_with_capacity(row.spans.len(), 0)?;
        for (index, span) in row.spans.iter().enumerate() {
            let entry = lua.create_table_with_capacity(0, 9)?;
            entry.set("start", lua_int(span.start))?;
            entry.set("stop", lua_int(span.stop))?;
            entry.set("fg", span.fg.map(crate::color::Color::name))?;
            entry.set("bg", span.bg.map(crate::color::Color::name))?;
            entry.set("bold", span.attrs.is_bold())?;
            entry.set("italic", span.attrs.is_italic())?;
            entry.set("underline", span.attrs.is_underline())?;
            entry.set("inverse", span.attrs.is_reverse())?;
            entry.set("strikethrough", span.attrs.is_strike())?;
            spans.set(index + 1, entry)?;
        }
        table.set("spans", spans)?;
        Ok(table)
    }

    fn row_limit(opts: Option<&LuaTable>) -> LuaResult<usize> {
        let Some(limit) = opts
            .map(|opts| opts.get::<Option<i64>>("limit"))
            .transpose()?
            .flatten()
        else {
            return Ok(MAX_ROWS);
        };
        usize::try_from(limit)
            .ok()
            .filter(|limit| (1..=MAX_ROWS).contains(limit))
            .ok_or_else(|| {
                LuaError::RuntimeError(format!("limit must be between 1 and {MAX_ROWS}"))
            })
    }

    fn lines(
        lua: &Lua,
        id: u64,
        first: i64,
        last: Option<i64>,
        opts: Option<&LuaTable>,
    ) -> LuaResult<LuaTable> {
        let limit = row_limit(opts)?;
        let rows = live_of(lua, id)?
            .lines(first, last, limit)
            .map_err(|error| LuaError::RuntimeError(error.to_string()))?;
        let table = lua.create_table_with_capacity(rows.len(), 0)?;
        for (index, row) in rows.iter().enumerate() {
            table.set(index + 1, row_table(lua, row)?)?;
        }
        Ok(table)
    }

    fn send(lua: &Lua, id: u64, data: &LuaString) -> LuaResult<()> {
        let shared = handles_api::shared_state(lua)?;
        let mut state = shared.borrow_mut();
        if !state.is_active {
            return Err(LuaError::RuntimeError(
                "cannot send to terminal: plugin generation is retired".into(),
            ));
        }
        if state.snapshot(id).is_none() {
            return Err(state.missing(id, format!("buffer {id} is closed")));
        }
        state.mutations.push(PluginMutation::TermInput {
            buf: DocumentId::new(id),
            data: data.as_bytes().to_vec(),
        });
        Ok(())
    }

    impl LuaUserData for TermHandle {
        fn add_methods<M: LuaUserDataMethods<Self>>(methods: &mut M) {
            methods.add_method("buf", |lua, this, ()| {
                handles_api::read_open(lua, this.id, |_, _| Ok(()))?;
                handles_api::buf_value(lua, this.id)
            });
            methods.add_method("is_valid", |lua, this, ()| {
                handles_api::is_open(lua, this.id)
            });
            methods.add_method("send", |lua, this, data: LuaString| {
                send(lua, this.id, &data)
            });
            methods.add_method("info", |lua, this, ()| {
                let info = live_of(lua, this.id)?.info();
                info_table(lua, this.id, &info)
            });
            methods.add_method(
                "lines",
                |lua, this, (first, last, opts): (i64, Option<i64>, Option<LuaTable>)| {
                    lines(lua, this.id, first, last, opts.as_ref())
                },
            );
            methods.add_meta_method(LuaMetaMethod::ToString, |_, this, ()| {
                Ok(format!("term:{}", this.id))
            });
        }
    }
}
