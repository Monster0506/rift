use std::sync::LazyLock;

const HEADER: &str = include_str!("../../types/rift.d.lua");

pub(crate) static API: LazyLock<Vec<(&'static str, &'static str)>> = LazyLock::new(|| {
    let mut entries = Vec::new();
    let mut layer = "Rust";
    for line in HEADER.lines() {
        if let Some(value) = line.strip_prefix("---@layer ") {
            layer = value.trim();
        } else if let Some(rest) = line.strip_prefix("function rift.") {
            if let Some(end) = rest.find('(') {
                entries.push((&rest[..end], layer));
            }
            layer = "Rust";
        }
    }
    entries.sort_unstable();
    entries
});
