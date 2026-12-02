use super::{read_open, shared_state, BufHandle};
use crate::document::{DocumentId, LocationEntry};
use crate::plugin::PluginMutation;
use mlua::prelude::*;

pub(super) fn register<M: mlua::UserDataMethods<BufHandle>>(methods: &mut M) {
    methods.add_method("location_list", |lua, this, ()| {
        read_open(lua, this.id, |_, snapshot| {
            let entries = snapshot
                .location_list
                .as_ref()
                .ok_or_else(|| LuaError::RuntimeError("buffer is not a location list".into()))?;
            let rows = lua.create_table()?;
            for entry in entries {
                let row = lua.create_table()?;
                row.set("uri", entry.uri.as_str())?;
                row.set("line", entry.line)?;
                row.set("col", entry.col)?;
                row.set("display", entry.display.as_str())?;
                rows.push(row)?;
            }
            Ok(rows)
        })
    });
    methods.add_method("set_location_list", |lua, this, rows: LuaTable| {
        let mut entries = Vec::new();
        for row in rows.sequence_values::<LuaTable>() {
            let row = row?;
            let display: String = row.get("display")?;
            if display.contains(['\r', '\n']) {
                return Err(LuaError::RuntimeError(
                    "location list display must be a single line".into(),
                ));
            }
            entries.push(LocationEntry {
                uri: row.get("uri")?,
                line: row.get("line")?,
                col: row.get("col")?,
                display,
            });
        }
        let shared = shared_state(lua)?;
        let mut state = shared.borrow_mut();
        if !state.is_active {
            return Err(LuaError::RuntimeError(
                "plugin generation is retired".into(),
            ));
        }
        if state.snapshot(this.id).is_none() {
            return Err(state.missing(this.id, format!("buffer {} is closed", this.id)));
        }
        let snapshot = state.bufs.get_mut(&this.id).expect("open snapshot");
        let current = snapshot
            .location_list
            .as_mut()
            .ok_or_else(|| LuaError::RuntimeError("buffer is not a location list".into()))?;
        current.clone_from(&entries);
        state.mutations.push(PluginMutation::SetLocationList {
            buf: DocumentId::new(this.id),
            entries,
        });
        Ok(())
    });
}
