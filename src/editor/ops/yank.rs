use super::super::Editor;
use crate::clipboard::Clip;
#[cfg(feature = "plugins")]
use crate::plugin::events::EventPayload;
use crate::term::TerminalBackend;

impl<T: TerminalBackend> Editor<T> {
    pub(in crate::editor) fn yank_from_buffer(&mut self, clip: Clip) {
        if self.active_doc_is(crate::document::Document::is_registers) {
            self.active_document().set_register_local_clip(clip);
        } else {
            self.yank(clip);
        }
    }

    pub(crate) fn yank(&mut self, clip: Clip) {
        self.explorer_register = None;
        #[cfg(feature = "plugins")]
        let event = self.wants_event("TextYank").then(|| {
            let mut text = Vec::new();
            for ch in clip.text() {
                ch.encode_utf8(&mut text);
            }
            EventPayload::TextYank {
                buf: self.active_document_id(),
                kind: clip.kind(),
                range: clip.span(),
                text,
            }
        });
        self.clipboard_ring.push(clip);
        self.registers.revision += 1;
        #[cfg(feature = "plugins")]
        if let Some(event) = event {
            self.raise(event);
        }
    }
}
