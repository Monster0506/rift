use super::api_table::FUNCTIONS;
use std::sync::LazyLock;

pub(crate) static API: LazyLock<Vec<(&'static str, &'static str)>> = LazyLock::new(|| {
    let mut entries: Vec<_> = FUNCTIONS
        .iter()
        .map(|function| (function.name, if function.lua { "Lua" } else { "Rust" }))
        .collect();
    entries.sort_unstable();
    entries
});
