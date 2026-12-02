use super::{LuaHost, LuaSharedState};
use crate::plugin::PluginMutation;
use mlua::prelude::*;
use std::collections::HashMap;

struct Completion {
    callback: LuaFunction,
    plugin: Option<String>,
}

#[derive(Default)]
pub(super) struct Completions {
    next_id: u64,
    pending: HashMap<u64, Completion>,
}

impl Completions {
    pub(super) fn remove_owned(&mut self, plugin: &str) {
        self.pending
            .retain(|_, completion| completion.plugin.as_deref() != Some(plugin));
    }
}

impl LuaSharedState {
    pub(super) fn queue_completion(&mut self, callback: Option<LuaFunction>, span: usize) {
        let Some(callback) = callback else {
            return;
        };
        self.completions.next_id += 1;
        let id = self.completions.next_id;
        let plugin = self.current_plugin.clone();
        self.completions
            .pending
            .insert(id, Completion { callback, plugin });
        self.mutations.push(PluginMutation::Completion { id, span });
    }

    pub(super) fn queue_completing(
        &mut self,
        mutation: PluginMutation,
        callback: Option<LuaFunction>,
    ) {
        self.mutations.push(mutation);
        self.queue_completion(callback, 1);
    }
}

impl LuaHost {
    pub(in crate::plugin) fn complete_callback(&self, id: u64, error: Option<&str>) {
        let Some(Completion { callback, plugin }) =
            self.shared.borrow_mut().completions.pending.remove(&id)
        else {
            return;
        };
        let plugin = plugin.as_deref();
        if self.is_disabled(plugin) {
            return;
        }
        if let Err(failure) = self.call_plugin(plugin, Self::AUTO_DISPATCH_BUDGET, || {
            callback.call::<()>(error)
        }) {
            self.report_error(plugin, "completion callback", &failure);
        }
    }
}
