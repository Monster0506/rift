//! `rift.anim`: frame callbacks on the editor's shared animation clock.
use super::timer_api::shared_state;
use super::{LuaHost, LuaSharedState};
use crate::plugin::lua_value::lua_int;
use crate::time::Instant;
use mlua::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

type Shared = Rc<RefCell<LuaSharedState>>;

/// Pending frame callbacks one plugin may hold at once.
const FRAME_QUOTA: usize = 64;

struct Request {
    id: u64,
    callback: LuaFunction,
    plugin: Option<Rc<str>>,
}

/// Callbacks waiting for the next paint. Each runs once; a callback that
/// wants another frame requests it again.
#[derive(Default)]
pub(super) struct FrameRequests {
    next_id: u64,
    pending: Vec<Request>,
}

impl FrameRequests {
    pub(super) fn remove_owned(&mut self, plugin: &str) {
        self.pending
            .retain(|request| request.plugin.as_deref() != Some(plugin));
    }

    fn cancel(&mut self, id: u64) -> bool {
        let before = self.pending.len();
        self.pending.retain(|request| request.id != id);
        self.pending.len() != before
    }

    fn contains(&self, id: u64) -> bool {
        self.pending.iter().any(|request| request.id == id)
    }
}

struct FrameHandle {
    id: u64,
}

impl mlua::UserData for FrameHandle {
    fn add_fields<F: mlua::UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("id", |_, this| Ok(lua_int(this.id)));
    }

    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("cancel", |lua, this, ()| {
            Ok(shared_state(lua)?.borrow_mut().frames.cancel(this.id))
        });
        methods.add_method("is_valid", |lua, this, ()| {
            Ok(shared_state(lua)?.borrow().frames.contains(this.id))
        });
    }
}

pub(super) fn register(lua: &Lua, api: &LuaTable, shared: &Shared) -> LuaResult<()> {
    let anim = lua.create_table()?;
    let sh = Rc::clone(shared);
    anim.set(
        "frame",
        lua.create_function(move |lua, callback: LuaFunction| {
            let id = {
                let mut state = sh.borrow_mut();
                let plugin = state.current_plugin.as_deref().map(Rc::from);
                let owned = state
                    .frames
                    .pending
                    .iter()
                    .filter(|request| request.plugin == plugin)
                    .count();
                if owned >= FRAME_QUOTA {
                    return Err(LuaError::RuntimeError(format!(
                        "frame request quota exceeded ({FRAME_QUOTA} per plugin)"
                    )));
                }
                state.frames.next_id += 1;
                let id = state.frames.next_id;
                state.frames.pending.push(Request {
                    id,
                    callback,
                    plugin,
                });
                id
            };
            lua.create_userdata(FrameHandle { id })
        })?,
    )?;
    anim.set(
        "ease_out",
        lua.create_function(|_, t: f64| {
            if t.is_nan() {
                return Err(LuaError::RuntimeError(
                    "rift.anim.ease_out: progress is NaN".into(),
                ));
            }
            Ok(crate::motion::ease_out(t))
        })?,
    )?;
    api.set("anim", anim)
}

impl LuaHost {
    pub(in crate::plugin) fn wants_frame(&self) -> bool {
        !self.shared.borrow().frames.pending.is_empty()
    }

    /// Run every callback requested before this frame. Requests made while
    /// they run wait for the next frame.
    pub(in crate::plugin) fn fire_frames(&self, now: Instant, still: bool) -> bool {
        let pending = std::mem::take(&mut self.shared.borrow_mut().frames.pending);
        let now = super::files_api::clock_ms(now);
        let mut fired = false;
        for request in pending {
            let plugin = request.plugin.as_deref();
            if self.is_disabled(plugin) {
                continue;
            }
            fired = true;
            if let Err(error) = self.call_plugin(plugin, Self::AUTO_DISPATCH_BUDGET, || {
                request.callback.call::<()>((now, still))
            }) {
                self.report_error(plugin, "anim.frame", &error);
            }
        }
        fired
    }
}
