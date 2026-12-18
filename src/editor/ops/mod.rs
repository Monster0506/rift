pub(crate) mod buffers;
#[cfg(feature = "plugins")]
mod events;
#[cfg(feature = "plugins")]
pub(crate) use events::EditorEvent;
mod ex;
mod files;
mod lsp;
pub(super) mod notify;
mod options;
pub(in crate::editor) mod quit;
mod registers;
pub(super) mod save;
pub(super) mod search;
pub(crate) mod windows;
mod yank;
